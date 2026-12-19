//! Generate installer constants from the reviewed native artifact inventory.
use std::collections::BTreeSet;
use std::path::PathBuf;

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") &&
        std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        // The filename contains "setup", which otherwise invokes Windows'
        // legacy installer-detection heuristic and requires elevation. This
        // tool writes the user's checkout/cache and must run as that user.
        println!("cargo:rustc-link-arg-bin=ode-opentui-setup=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bin=ode-opentui-setup=/MANIFESTUAC:level='asInvoker' uiAccess='false'"
        );
    }
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let pin = manifest.join("../../vendor/opentui-native.json");
    println!("cargo:rerun-if-changed={}", pin.display());
    let value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(pin).expect("Read native inventory"))
            .expect("Parse native inventory");
    assert_eq!(value["schema"], 1, "Unsupported native inventory schema");
    let fields = value
        .as_object()
        .expect("Native inventory object")
        .keys()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    assert_eq!(fields, BTreeSet::from(["schema", "version", "header_fnv1a64", "archives"]));
    let version = value["version"].as_str().expect("Native version");
    assert!(
        !version.is_empty() && version.bytes().all(|byte| byte.is_ascii_digit() || byte == b'.')
    );
    let header = value["header_fnv1a64"].as_str().expect("Native header hash");
    assert_eq!(header.len(), 16);
    assert!(
        header
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    );
    let archives = value["archives"].as_object().expect("Native archive hashes");
    assert_eq!(
        archives.keys().map(String::as_str).collect::<BTreeSet<_>>(),
        BTreeSet::from([
            "darwin-arm64",
            "darwin-x64",
            "linux-arm64",
            "linux-arm64-musl",
            "linux-x64",
            "linux-x64-musl",
            "windows-arm64",
            "windows-x64",
        ])
    );
    let mut code = format!(
        "pub const VERSION: &str = {version:?};\npub const HEADER_FNV1A64: u64 = 0x{header};\npub const SHA256: [(&str, &str); 8] = [\n"
    );
    for (platform, digest) in archives {
        let digest = digest.as_str().expect("Archive SHA-256");
        assert_eq!(digest.len(), 64);
        assert!(
            digest
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        );
        code.push_str(&format!("({platform:?}, {digest:?}),\n"));
    }
    code.push_str("];\n");
    std::fs::write(
        PathBuf::from(std::env::var_os("OUT_DIR").expect("Build output")).join("native_pin.rs"),
        code,
    )
    .expect("Write native constants");
}
