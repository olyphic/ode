use std::env;
use std::path::PathBuf;

mod build_verify;

fn main() {
    println!("cargo:rerun-if-env-changed=ODE_AUDIO_FFMPEG_DIR");
    println!("cargo:rerun-if-changed=native/decoder.c");
    println!("cargo:rerun-if-changed=native/decoder.h");
    let prefix = PathBuf::from(env::var_os("ODE_AUDIO_FFMPEG_DIR").expect(
        "ODE_AUDIO_FFMPEG_DIR must point to the verified target FFmpeg audio prefix; run ode-opentui-setup --audio-native first",
    ));
    build_verify::verify(&prefix, &env::var("TARGET").unwrap());
    let target = env::var("CARGO_CFG_TARGET_OS").unwrap();
    assert!(
        prefix.join("include/libavformat/avformat.h").is_file(),
        "FFmpeg audio headers missing from ODE_AUDIO_FFMPEG_DIR"
    );
    cc::Build::new()
        .file("native/decoder.c")
        .std("c11")
        .include(prefix.join("include"))
        .warnings(true)
        .compile("ode_audio_decoder");
    let libraries = if target == "windows" {
        // GNU COFF archives are accepted by MSVC's linker, but rustc's MSVC
        // library search expects .lib names. Copy only after verifying the
        // target prefix, and never modify that prefix or its signed inventory.
        let output = PathBuf::from(env::var_os("OUT_DIR").unwrap());
        for library in ["avformat", "avcodec", "swresample", "avutil"] {
            std::fs::copy(
                prefix.join(format!("lib/lib{library}.a")),
                output.join(format!("{library}.lib")),
            )
            .expect("copy verified FFmpeg COFF archive for MSVC");
        }
        output
    } else {
        prefix.join("lib")
    };
    println!("cargo:rustc-link-search=native={}", libraries.display());
    for lib in ["avformat", "avcodec", "swresample", "avutil"] {
        println!("cargo:rustc-link-lib=static={lib}");
    }
    match target.as_str() {
        "macos" => {
            println!("cargo:rustc-link-lib=framework=CoreFoundation");
            println!("cargo:rustc-link-lib=framework=AudioToolbox");
            println!("cargo:rustc-link-lib=framework=CoreAudio");
            println!("cargo:rustc-link-lib=framework=CoreServices");
            println!("cargo:rustc-link-lib=m");
        },
        "linux" => {
            println!("cargo:rustc-link-lib=m");
            println!("cargo:rustc-link-lib=pthread");
        },
        "windows" => {
            for lib in [
                "bcrypt",
                "ole32",
                "advapi32",
                "ws2_32",
                "secur32",
                "legacy_stdio_definitions",
            ] {
                println!("cargo:rustc-link-lib={lib}");
            }
        },
        _ => panic!("unsupported ode-audio target"),
    }
}
