// Modified for ode in 2026. See NOTICE for attribution.
use std::error::Error;
use std::path::PathBuf;
use std::process::Command;

use vergen_gitcl::{Emitter, Gitcl};

mod build_audio;

fn main() -> Result<(), Box<dyn Error>> {
    let gitctl = Gitcl::builder().sha(true).build();
    Emitter::default().add_instructions(&gitctl)?.emit()?;
    build_audio::prepare()?;

    println!("cargo:rerun-if-changed=tools/macos-notifications/helper.m");
    println!("cargo:rerun-if-changed=tools/macos-notifications/broker.m");
    println!("cargo:rerun-if-changed=tools/macos-notifications/Info.plist");
    println!("cargo:rerun-if-env-changed=MACOSX_DEPLOYMENT_TARGET");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") &&
        std::env::var_os("CARGO_FEATURE_DESKTOP").is_some()
    {
        macos_notification_helper()?;
    }

    println!("cargo:rerun-if-changed=tools/windows-notifications/activator.cpp");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") &&
        std::env::var_os("CARGO_FEATURE_DESKTOP").is_some()
    {
        windows_notification_helper()?;
    }
    Ok(())
}

fn windows_notification_helper() -> Result<(), Box<dyn Error>> {
    if std::env::consts::OS != "windows" ||
        std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc")
    {
        return Err("Windows desktop notifications require a native Windows MSVC build.".into());
    }
    let output = PathBuf::from(std::env::var_os("OUT_DIR").ok_or("Missing OUT_DIR")?);
    let compiler = cc::Build::new().cpp(true).get_compiler();
    let status = compiler
        .to_command()
        .current_dir(&output)
        .args([
            "/nologo",
            "/std:c++17",
            "/MT",
            "/EHsc",
            "/DUNICODE",
            "/D_UNICODE",
            "/W4",
            "/WX",
        ])
        .arg(std::env::current_dir()?.join("tools/windows-notifications/activator.cpp"))
        .arg(format!("/Fe:{}", output.join("ode-notification-activator.exe").display()))
        .args([
            "/link",
            "/SUBSYSTEM:WINDOWS",
            "ole32.lib",
            "shell32.lib",
            "advapi32.lib",
            "user32.lib",
        ])
        .status()?;
    if !status.success() {
        return Err("Could not compile Windows notification activator.".into());
    }
    Ok(())
}

fn macos_notification_helper() -> Result<(), Box<dyn Error>> {
    if std::env::consts::OS != "macos" {
        return Err(
            "Building macOS desktop notifications requires the macOS SDK and codesign.".into()
        );
    }
    let architecture = match std::env::var("CARGO_CFG_TARGET_ARCH")?.as_str() {
        "aarch64" => "arm64",
        "x86_64" => "x86_64",
        _ => return Err("Unsupported macOS notification helper architecture.".into()),
    };
    // The modern banner/list presentation API requires macOS 11 on both architectures.
    let deployment = std::env::var("MACOSX_DEPLOYMENT_TARGET").unwrap_or_else(|_| "11.0".into());
    let components: Vec<_> = deployment.split('.').collect();
    if components.is_empty() ||
        components.len() > 3 ||
        components.iter().any(|component| {
            component.is_empty() || !component.bytes().all(|byte| byte.is_ascii_digit())
        })
    {
        return Err("Invalid MACOSX_DEPLOYMENT_TARGET version.".into());
    }
    let major: u32 = deployment.split('.').next().unwrap_or("").parse()?;
    if major < 11 {
        return Err("macOS desktop notifications require MACOSX_DEPLOYMENT_TARGET >= 11.0.".into());
    }
    let bundle = PathBuf::from(std::env::var_os("OUT_DIR").ok_or("Missing OUT_DIR")?)
        .join("OdeNotifications.app");
    if bundle.exists() {
        std::fs::remove_dir_all(&bundle)?;
    }
    let macos = bundle.join("Contents/MacOS");
    std::fs::create_dir_all(&macos)?;
    let plist = std::fs::read_to_string("tools/macos-notifications/Info.plist")?;
    let minimum = "<key>LSMinimumSystemVersion</key><string>11.0</string>";
    if !plist.contains(minimum) {
        return Err("macOS notification helper minimum-version template changed.".into());
    }
    std::fs::write(
        bundle.join("Contents/Info.plist"),
        plist.replace(
            minimum,
            &format!("<key>LSMinimumSystemVersion</key><string>{deployment}</string>"),
        ),
    )?;
    let status = Command::new("xcrun")
        .args([
            "clang",
            "-fobjc-arc",
            "-fblocks",
            "-O2",
            "-Wall",
            "-Wextra",
            "-Werror",
            "-arch",
            architecture,
        ])
        .arg(format!("-mmacosx-version-min={deployment}"))
        .args([
            "-framework",
            "Foundation",
            "-framework",
            "AppKit",
            "-framework",
            "CoreServices",
            "-framework",
            "UserNotifications",
            "tools/macos-notifications/helper.m",
            "tools/macos-notifications/broker.m",
            "-o",
        ])
        .arg(macos.join("ode-notifications"))
        .status()?;
    if !status.success() {
        return Err("Could not compile macOS notification helper.".into());
    }
    let status = Command::new("codesign")
        .args(["--force", "--sign", "-", "--timestamp=none"])
        .arg(&bundle)
        .status()?;
    if !status.success() {
        return Err("Could not sign macOS notification helper.".into());
    }
    let status = Command::new("codesign")
        .args(["--verify", "--strict"])
        .arg(&bundle)
        .status()?;
    if !status.success() {
        return Err("macOS notification helper signature verification failed.".into());
    }
    Ok(())
}
