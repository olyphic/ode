//! Frozen installer contract, kept self-contained for native VM helper builds.
//! Update together with tools/audio-native/ffmpeg.json and opentui-setup/audio.rs.
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

use serde_json::json;
use sha2::{Digest, Sha256};

const MARKER: &str = ".ode-audio-ffmpeg.json";

fn flags() -> Vec<&'static str> {
    vec![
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
}

fn files(root: &Path, directory: &Path, result: &mut BTreeMap<String, String>) {
    for entry in fs::read_dir(directory).expect("read FFmpeg artifact directory") {
        let entry = entry.expect("read FFmpeg artifact entry");
        let kind = entry.file_type().expect("inspect FFmpeg artifact");
        assert!(!kind.is_symlink(), "linked FFmpeg artifact");
        let path = entry.path();
        if kind.is_dir() {
            files(root, &path, result);
            continue;
        }
        assert!(kind.is_file(), "non-regular FFmpeg artifact");
        if path.file_name().is_some_and(|name| name == MARKER) {
            continue;
        }
        let name = path
            .strip_prefix(root)
            .unwrap()
            .to_str()
            .expect("UTF-8 artifact name")
            .replace('\\', "/");
        let mut file = File::open(&path).expect("open FFmpeg artifact");
        assert!(
            file.metadata().unwrap().len() <= 256 * 1024 * 1024,
            "FFmpeg artifact exceeds limit"
        );
        let mut hash = Sha256::new();
        let mut buffer = [0; 65536];
        loop {
            let count = file.read(&mut buffer).expect("hash FFmpeg artifact");
            if count == 0 {
                break;
            }
            hash.update(&buffer[..count]);
        }
        println!("cargo:rerun-if-changed={}", path.display());
        result.insert(name, format!("{:x}", hash.finalize()));
    }
}

pub fn verify(prefix: &Path, target: &str) {
    let metadata = fs::symlink_metadata(prefix).expect("FFmpeg audio prefix unavailable");
    assert!(
        metadata.is_dir() && !metadata.file_type().is_symlink(),
        "FFmpeg prefix must be an ordinary directory"
    );
    let marker = prefix.join(MARKER);
    let metadata = fs::symlink_metadata(&marker)
        .expect("missing FFmpeg verification marker; run ode-opentui-setup --audio-native");
    assert!(
        metadata.is_file() &&
            !metadata.file_type().is_symlink() &&
            metadata.len() <= 2 * 1024 * 1024,
        "invalid FFmpeg verification marker"
    );
    let value: serde_json::Value =
        serde_json::from_slice(&fs::read(&marker).expect("read FFmpeg marker"))
            .expect("parse FFmpeg marker");
    let source = json!({"schema":1,"version":"9.0.2","url":"https://ffmpeg.org/releases/ffmpeg-9.0.2.tar.xz","sha256":"8c3850283eb25fa026482078a04051e0be17347b09ef81a0849bec15a96e002e"});
    let revision = if target.contains("windows") { 5 } else { 2 };
    assert_eq!(value["target"], target, "FFmpeg artifact target mismatch");
    assert_eq!(value["revision"], revision, "FFmpeg recipe revision mismatch");
    assert_eq!(value["source"], source, "FFmpeg source provenance mismatch");
    assert_eq!(value["configure"], json!(flags()), "FFmpeg codec/configuration mismatch");
    for library in ["avformat", "avcodec", "swresample", "avutil"] {
        assert!(
            prefix.join(format!("lib/lib{library}.a")).is_file(),
            "FFmpeg static library missing"
        );
    }
    let mut actual = BTreeMap::new();
    files(prefix, prefix, &mut actual);
    assert_eq!(value["files"], json!(actual), "FFmpeg artifact hashes mismatch");
    println!("cargo:rerun-if-changed={}", marker.display());
    println!("cargo:rerun-if-changed={}", prefix.display());
    println!("cargo:rerun-if-changed=build_verify.rs");
}
