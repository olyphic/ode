//! Explicit, offline-at-runtime FFmpeg preparation for the isolated audio helper.
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail, ensure};

use super::{MAX_FILE, download, file_digest, http_client};

const INVENTORY: &str = include_str!("../../audio-native/ffmpeg.json");
const MARKER: &str = ".ode-audio-ffmpeg.json";
const REVISION: u32 = 2;
const MAX_SOURCE_ARCHIVE: u64 = 128 * 1024 * 1024;

fn revision(platform: &str) -> u32 {
    if platform.starts_with("windows-") {
        7
    } else {
        REVISION
    }
}
const LIBRARIES: [&str; 4] = ["avformat", "avcodec", "swresample", "avutil"];
const HEADERS: [&str; 4] = [
    "libavformat/avformat.h",
    "libavcodec/avcodec.h",
    "libavutil/avutil.h",
    "libswresample/swresample.h",
];

pub(crate) fn triple(platform: &str) -> Result<&'static str> {
    Ok(match platform {
        "darwin-arm64" => "aarch64-apple-darwin",
        "darwin-x64" => "x86_64-apple-darwin",
        "linux-arm64" => "aarch64-unknown-linux-gnu",
        "linux-x64" => "x86_64-unknown-linux-gnu",
        "linux-arm64-musl" => "aarch64-unknown-linux-musl",
        "linux-x64-musl" => "x86_64-unknown-linux-musl",
        "windows-arm64" => "aarch64-pc-windows-msvc",
        "windows-x64" => "x86_64-pc-windows-msvc",
        _ => bail!("Unsupported audio target"),
    })
}

fn flags() -> Vec<String> {
    [
        "--disable-everything",
        "--disable-autodetect",
        "--disable-programs",
        "--disable-doc",
        "--disable-debug",
        "--disable-network",
        "--disable-avdevice",
        "--disable-avfilter",
        "--disable-swscale",
        "--disable-encoders",
        "--disable-muxers",
        "--disable-indevs",
        "--disable-outdevs",
        "--disable-hwaccels",
        "--disable-filters",
        "--disable-bzlib",
        "--disable-iconv",
        "--disable-lzma",
        "--disable-zlib",
        "--disable-gpl",
        "--disable-version3",
        "--disable-nonfree",
        "--disable-shared",
        "--enable-static",
        "--enable-small",
        "--disable-asm",
        "--enable-pic",
        "--enable-avformat",
        "--enable-avcodec",
        "--enable-swresample",
        "--enable-demuxer=ogg,wav,mp3",
        "--enable-decoder=opus,mp3float,pcm_s16le,pcm_s24le,pcm_s32le,pcm_f32le",
        "--enable-parser=opus,mpegaudio",
        "--enable-protocol=file",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}

fn run(command: &mut Command) -> Result<()> {
    let status = command.status().with_context(|| format!("Start {command:?}"))?;
    ensure!(status.success(), "Command failed ({status}): {command:?}");
    Ok(())
}

fn host_compiler(selected: Option<&str>) -> Result<&str> {
    let compiler = selected.unwrap_or("cc");
    ensure!(!compiler.trim().is_empty(), "HOST_CC must name a host C compiler");
    Ok(compiler)
}

fn acquire_archive(
    source: &serde_json::Value,
    selected: Option<&Path>,
    archive: &Path,
) -> Result<()> {
    if let Some(selected) = selected {
        let metadata = fs::symlink_metadata(selected)?;
        ensure!(
            metadata.is_file() &&
                !metadata.file_type().is_symlink() &&
                metadata.len() <= MAX_SOURCE_ARCHIVE,
            "Selected FFmpeg source must be a bounded ordinary file"
        );
        let input = File::open(selected)?;
        ensure!(
            input.metadata()?.len() <= MAX_SOURCE_ARCHIVE,
            "Selected FFmpeg source exceeds limit"
        );
        let mut output = File::create(archive)?;
        let copied = std::io::copy(&mut input.take(MAX_SOURCE_ARCHIVE + 1), &mut output)?;
        ensure!(copied <= MAX_SOURCE_ARCHIVE, "Selected FFmpeg source exceeds limit");
    } else {
        download(
            &http_client(std::time::Duration::from_secs(120), true)?,
            source["url"].as_str().context("Source URL")?,
            archive,
            MAX_SOURCE_ARCHIVE,
        )?;
    }
    ensure!(
        file_digest(archive, MAX_SOURCE_ARCHIVE)? ==
            source["sha256"].as_str().context("Source hash")?,
        "FFmpeg source SHA256 mismatch"
    );
    Ok(())
}

fn zig_library_directory() -> Result<PathBuf> {
    let output = Command::new("zig").arg("env").output()?;
    ensure!(output.status.success(), "Could not inspect Zig toolchain");
    // Zig 0.16 emits ZON; earlier versions emit JSON. The selected field is a
    // string literal in both, so parse its escaping rather than splitting paths.
    if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&output.stdout) {
        return Ok(PathBuf::from(value["lib_dir"].as_str().context("Zig lib_dir")?));
    }
    let text = std::str::from_utf8(&output.stdout)?;
    let field = text
        .lines()
        .find_map(|line| line.trim().strip_prefix(".lib_dir = "))
        .context("Zig lib_dir field")?
        .trim_end_matches(',');
    Ok(PathBuf::from(serde_json::from_str::<String>(field)?))
}

fn manifest_files(
    root: &Path,
    directory: &Path,
    files: &mut BTreeMap<String, String>,
) -> Result<()> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        ensure!(!kind.is_symlink(), "Linked native artifact");
        if kind.is_dir() {
            manifest_files(root, &entry.path(), files)?;
        } else {
            ensure!(kind.is_file(), "Non-regular native artifact");
            let path = entry.path();
            if path.file_name().is_some_and(|name| name == MARKER) {
                continue;
            }
            let name = path
                .strip_prefix(root)?
                .to_str()
                .context("Non-UTF8 artifact")?
                .replace('\\', "/");
            files.insert(name, file_digest(&path, MAX_FILE)?);
        }
    }
    Ok(())
}

fn verify(prefix: &Path, platform: &str, source: &serde_json::Value) -> Result<bool> {
    if !prefix.exists() {
        return Ok(false);
    }
    ensure!(fs::symlink_metadata(prefix)?.is_dir(), "Native audio prefix must be a directory");
    ensure!(!fs::symlink_metadata(prefix)?.file_type().is_symlink(), "Linked native audio prefix");
    let marker = prefix.join(MARKER);
    if !marker.exists() {
        return Ok(false);
    }
    let marker_metadata = fs::symlink_metadata(&marker)?;
    ensure!(
        marker_metadata.is_file() && !marker_metadata.file_type().is_symlink(),
        "Audio marker must be an ordinary file"
    );
    let mut bytes = Vec::new();
    File::open(marker)?.take(2 * 1024 * 1024 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 2 * 1024 * 1024, "Audio marker exceeds limit");
    let value: serde_json::Value = serde_json::from_slice(&bytes)?;
    if value["revision"] != revision(platform) ||
        value["target"] != triple(platform)? ||
        value["source"] != *source ||
        value["configure"] != serde_json::json!(flags())
    {
        return Ok(false);
    }
    for library in LIBRARIES {
        ensure!(prefix.join(format!("lib/lib{library}.a")).is_file(), "Missing {library} archive");
    }
    for header in HEADERS {
        ensure!(prefix.join("include").join(header).is_file(), "Missing {header}");
    }
    let mut actual = BTreeMap::new();
    manifest_files(prefix, prefix, &mut actual)?;
    Ok(value["files"] == serde_json::to_value(actual)?)
}

/// Build a separate prefix; OpenTUI's pinned video installation is never modified.
/// A Windows target is cross-built with Zig on a POSIX host and linked/tested by
/// the native MSVC helper build. No network download occurs in the player.
pub fn prepare(
    workspace: &Path,
    platform: &str,
    force: bool,
    verify_only: bool,
) -> Result<PathBuf> {
    let target = triple(platform)?;
    let prefix = workspace.join(".opentui/audio-native").join(target);
    let source: serde_json::Value = serde_json::from_str(INVENTORY)?;
    ensure!(source["schema"] == 1, "Unsupported audio source inventory");
    if !force && verify(&prefix, platform, &source)? {
        println!("Verified audio decoder at {}", prefix.display());
        return Ok(prefix);
    }
    ensure!(
        !verify_only,
        "Missing or changed audio artifacts; run --audio-native on a POSIX build host"
    );
    ensure!(
        cfg!(unix),
        "FFmpeg source preparation requires a POSIX host; copy a prepared target prefix to Windows and use --audio-native --verify"
    );
    let parent = prefix.parent().context("Missing prefix parent")?;
    fs::create_dir_all(parent)?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(parent.join(".build.lock"))?;
    lock.try_lock().context("Another audio native build is running")?;
    if prefix.exists() {
        let metadata = fs::symlink_metadata(&prefix)?;
        ensure!(
            metadata.is_dir() && !metadata.file_type().is_symlink(),
            "Refusing linked or non-directory audio prefix"
        );
        let marker = fs::symlink_metadata(prefix.join(MARKER))
            .context("Refusing to replace unrecognized audio prefix")?;
        ensure!(
            marker.is_file() && !marker.file_type().is_symlink(),
            "Refusing to replace unrecognized audio prefix"
        );
    }
    let temporary = tempfile::Builder::new().prefix("audio-build-").tempdir_in(parent)?;
    let archive = temporary.path().join("ffmpeg.tar.xz");
    let selected = std::env::var_os("ODE_AUDIO_SOURCE_ARCHIVE").map(PathBuf::from);
    acquire_archive(&source, selected.as_deref(), &archive)?;
    run(Command::new("tar")
        .arg("-xf")
        .arg(&archive)
        .arg("-C")
        .arg(temporary.path()))?;
    let source_directory = temporary
        .path()
        .join(format!("ffmpeg-{}", source["version"].as_str().context("Source version")?));
    let build = temporary.path().join("build");
    let staging = temporary.path().join("prefix");
    fs::create_dir(&build)?;
    let arch = if platform.contains("arm64") {
        "aarch64"
    } else {
        "x86_64"
    };
    let mut arguments = flags();
    let selected_host = match std::env::var("HOST_CC") {
        Ok(value) => Some(value),
        Err(std::env::VarError::NotPresent) => None,
        Err(error) => return Err(error.into()),
    };
    // FFmpeg's cross-build bootstrap otherwise assumes a `gcc` executable,
    // which is absent from strict compiler environments such as Nix Darwin.
    // This is the build host's compiler, separate from the target decoder CC.
    arguments.push(format!("--host-cc={}", host_compiler(selected_host.as_deref())?));
    arguments.push(format!("--prefix={}", staging.display()));
    arguments.push(format!("--arch={arch}"));
    let compiler;
    if platform.starts_with("darwin-") {
        ensure!(cfg!(target_os = "macos"), "macOS audio builds require an Apple SDK host");
        arguments.extend([
            "--target-os=darwin".into(),
            "--enable-cross-compile".into(),
            format!("--cc=xcrun clang -arch {}", if arch == "aarch64" { "arm64" } else { arch }),
            "--extra-cflags=-O2 -mmacosx-version-min=13.0".into(),
            "--extra-ldflags=-mmacosx-version-min=13.0".into(),
        ]);
        compiler = "Apple clang".to_owned();
    } else {
        let zig_target = if platform.starts_with("windows-") {
            format!("{arch}-windows-gnu")
        } else if platform.ends_with("-musl") {
            format!("{arch}-linux-musl")
        } else {
            format!("{arch}-linux-gnu.2.17")
        };
        compiler = format!("zig cc -target {zig_target}");
        arguments.extend([
            "--enable-cross-compile".into(),
            format!("--cc={compiler}"),
            "--ar=zig ar".into(),
            "--ranlib=zig ranlib".into(),
            format!(
                "--target-os={}",
                if platform.starts_with("windows-") {
                    "mingw32"
                } else {
                    "linux"
                }
            ),
            if platform.starts_with("windows-") {
                "--extra-cflags=-O2 -D__USE_MINGW_ANSI_STDIO=0 -D_UCRT -fno-builtin-sin -fno-builtin-cos -fno-builtin-sinf -fno-builtin-cosf".into()
            } else {
                "--extra-cflags=-O2".into()
            },
        ]);
        if platform.starts_with("windows-") {
            // The helper uses one decoder thread. Avoid requiring MinGW's native
            // atomic thread backend when cross-compiling the Windows prefix.
            arguments.extend([
                "--disable-pthreads".into(),
                "--disable-w32threads".into(),
                "--disable-inline-asm".into(),
            ]);
        }
    }
    let configure = source_directory.join("configure");
    if platform == "windows-x64" {
        // Zig's COFF linker does not support GNU ld's --pic-executable.
        // Keep the explicit entry point and let the Windows probes link.
        let contents = fs::read_to_string(&configure)?;
        let old_flag = "-Wl,--pic-executable,-e,mainCRTStartup";
        ensure!(contents.matches(old_flag).count() == 1, "Unexpected FFmpeg linker probe");
        fs::write(&configure, contents.replace(old_flag, "-Wl,-e,mainCRTStartup"))?;
    }
    run(Command::new(configure).args(&arguments).current_dir(&build))?;
    if platform.starts_with("linux-") {
        // Zig's compatibility headers give configure a false-positive sysctl
        // result, but modern Linux libc has no sys/sysctl.h. Match OpenTUI's
        // existing FFmpeg source-build correction; fallback CPU detection works.
        let configuration = build.join("config.h");
        let contents = fs::read_to_string(&configuration)?;
        fs::write(
            configuration,
            contents.replace("#define HAVE_SYSCTL 1", "#define HAVE_SYSCTL 0"),
        )?;
    }
    if platform.starts_with("windows-") {
        // MinGW supplies these POSIX functions, but MSVC's UCRT does not.
        // Select FFmpeg's native Windows clock/sleep/file fallbacks instead.
        let configuration = build.join("config.h");
        let mut contents = fs::read_to_string(&configuration)?;
        for name in [
            "GETTIMEOFDAY",
            "CLOCK_GETTIME",
            "NANOSLEEP",
            "USLEEP",
            "MKSTEMP",
        ] {
            contents = contents
                .replace(&format!("#define HAVE_{name} 1"), &format!("#define HAVE_{name} 0"));
        }
        fs::write(configuration, contents)?;
    }
    let jobs = std::thread::available_parallelism().map_or(2, |count| count.get().min(4));
    run(Command::new("make").arg(format!("-j{jobs}")).current_dir(&build))?;
    run(Command::new("make").arg("install").current_dir(&build))?;
    fs::copy(source_directory.join("COPYING.LGPLv2.1"), staging.join("LICENSE-FFMPEG"))?;
    if platform.starts_with("windows-") {
        fs::copy(
            zig_library_directory()?.join("libc/mingw/COPYING"),
            staging.join("LICENSE-MINGW-W64"),
        )?;
    }
    fs::copy(&archive, staging.join("ffmpeg-source.tar.xz"))?;
    fs::copy(build.join("config.h"), staging.join("config.h"))?;
    let compiler_version = if platform.starts_with("darwin-") {
        Command::new("xcrun").args(["clang", "--version"]).output()?
    } else {
        Command::new("zig").arg("version").output()?
    };
    let mut files = BTreeMap::new();
    manifest_files(&staging, &staging, &mut files)?;
    let marker = serde_json::json!({"revision":revision(platform),"target":target,"source":source,"configure":flags(),"actual_configure":arguments,"compiler":compiler,"compiler_version":String::from_utf8_lossy(&compiler_version.stdout),"files":files});
    let mut output = File::create(staging.join(MARKER))?;
    serde_json::to_writer_pretty(&mut output, &marker)?;
    output.write_all(b"\n")?;
    output.sync_all()?;
    drop(output);
    ensure!(verify(&staging, platform, &source)?, "Audio prefix verification failed");
    let backup = temporary.path().join("previous");
    if prefix.exists() {
        fs::rename(&prefix, &backup)?;
    }
    if let Err(error) = fs::rename(&staging, &prefix) {
        if backup.exists() &&
            let Err(restore) = fs::rename(&backup, &prefix)
        {
            let retained = temporary.keep();
            bail!(
                "Audio activation failed ({error}); restoration failed ({restore}); backup at {}",
                retained.join("previous").display()
            );
        }
        return Err(error.into());
    }
    println!("Prepared audio decoder at {}", prefix.display());
    Ok(prefix)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_compiler_is_explicit_and_rejects_empty_overrides() {
        assert_eq!(host_compiler(None).unwrap(), "cc");
        assert_eq!(
            host_compiler(Some("/nix/store/toolchain/bin/cc")).unwrap(),
            "/nix/store/toolchain/bin/cc"
        );
        assert_eq!(host_compiler(Some("xcrun clang")).unwrap(), "xcrun clang");
        assert!(host_compiler(Some("")).is_err());
        assert!(host_compiler(Some(" \t\n")).is_err());
    }

    #[test]
    fn offline_source_is_copied_and_pinned_before_use() {
        let temporary = tempfile::tempdir().unwrap();
        let selected = temporary.path().join("selected.tar.xz");
        let destination = temporary.path().join("staging.tar.xz");
        fs::write(&selected, b"pinned fixture source").unwrap();
        let source = serde_json::json!({"sha256":file_digest(&selected, MAX_SOURCE_ARCHIVE).unwrap(),"url":"http://invalid.invalid/never-requested"});
        acquire_archive(&source, Some(&selected), &destination).unwrap();
        assert_eq!(fs::read(&destination).unwrap(), b"pinned fixture source");
        fs::write(&selected, b"changed source").unwrap();
        assert!(acquire_archive(&source, Some(&selected), &destination).is_err());
        let oversized = temporary.path().join("oversized.tar.xz");
        File::create(&oversized).unwrap().set_len(MAX_SOURCE_ARCHIVE + 1).unwrap();
        assert!(acquire_archive(&source, Some(&oversized), &destination).is_err());
        assert!(acquire_archive(&source, Some(temporary.path()), &destination).is_err());
        #[cfg(unix)]
        {
            let linked = temporary.path().join("linked.tar.xz");
            std::os::unix::fs::symlink(&selected, &linked).unwrap();
            assert!(acquire_archive(&source, Some(&linked), &destination).is_err());
        }
    }

    #[test]
    fn decoder_configuration_is_local_decode_only_and_separate() {
        let flags = flags();
        for required in [
            "--disable-network",
            "--disable-programs",
            "--disable-gpl",
            "--disable-nonfree",
            "--disable-autodetect",
            "--disable-shared",
            "--enable-demuxer=ogg,wav,mp3",
        ] {
            assert!(flags.iter().any(|flag| flag == required), "{required}");
        }
        assert!(!flags.iter().any(|flag| flag.contains("mov") || flag.contains("h264")));
        assert_eq!(triple("windows-arm64").unwrap(), "aarch64-pc-windows-msvc");
        assert!(triple("unknown").is_err());
    }

    fn fixture(root: &Path) -> serde_json::Value {
        for library in LIBRARIES {
            fs::create_dir_all(root.join("lib")).unwrap();
            fs::write(root.join(format!("lib/lib{library}.a")), b"archive").unwrap();
        }
        for header in HEADERS {
            let path = root.join("include").join(header);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"header").unwrap();
        }
        let source: serde_json::Value = serde_json::from_str(INVENTORY).unwrap();
        let mut files = BTreeMap::new();
        manifest_files(root, root, &mut files).unwrap();
        let marker = serde_json::json!({"revision":REVISION,"target":triple("darwin-arm64").unwrap(),"source":source,"configure":flags(),"files":files});
        fs::write(root.join(MARKER), serde_json::to_vec(&marker).unwrap()).unwrap();
        source
    }

    #[test]
    fn cache_rejects_changed_artifacts_target_and_missing_headers() {
        let temp = tempfile::tempdir().unwrap();
        let source = fixture(temp.path());
        assert!(verify(temp.path(), "darwin-arm64", &source).unwrap());
        assert!(!verify(temp.path(), "windows-arm64", &source).unwrap());
        fs::write(temp.path().join("lib/libavcodec.a"), b"changed").unwrap();
        assert!(!verify(temp.path(), "darwin-arm64", &source).unwrap());
        fixture(temp.path());
        fs::remove_file(temp.path().join("include/libavcodec/avcodec.h")).unwrap();
        assert!(verify(temp.path(), "darwin-arm64", &source).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn cache_rejects_symlinked_artifact_and_marker() {
        let temp = tempfile::tempdir().unwrap();
        let source = fixture(temp.path());
        let artifact = temp.path().join("lib/libavcodec.a");
        fs::remove_file(&artifact).unwrap();
        std::os::unix::fs::symlink("libavutil.a", &artifact).unwrap();
        assert!(verify(temp.path(), "darwin-arm64", &source).is_err());
        fs::remove_file(&artifact).unwrap();
        fixture(temp.path());
        let marker = temp.path().join(MARKER);
        fs::rename(&marker, temp.path().join("marker-target")).unwrap();
        std::os::unix::fs::symlink("marker-target", marker).unwrap();
        assert!(verify(temp.path(), "darwin-arm64", &source).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn force_does_not_replace_linked_or_unrecognized_destination() {
        let workspace = tempfile::tempdir().unwrap();
        let unrelated = tempfile::tempdir().unwrap();
        fs::write(unrelated.path().join(MARKER), b"not an install").unwrap();
        fs::write(unrelated.path().join("keep"), b"user file").unwrap();
        let prefix = workspace.path().join(".opentui/audio-native/aarch64-apple-darwin");
        fs::create_dir_all(prefix.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(unrelated.path(), &prefix).unwrap();
        assert!(prepare(workspace.path(), "darwin-arm64", true, false).is_err());
        assert!(fs::symlink_metadata(&prefix).unwrap().file_type().is_symlink());
        fs::remove_file(&prefix).unwrap();
        fs::create_dir(&prefix).unwrap();
        fs::write(prefix.join("keep"), b"another user file").unwrap();
        assert!(prepare(workspace.path(), "darwin-arm64", true, false).is_err());
        assert_eq!(fs::read(prefix.join("keep")).unwrap(), b"another user file");
        assert_eq!(fs::read(unrelated.path().join("keep")).unwrap(), b"user file");
    }
}
