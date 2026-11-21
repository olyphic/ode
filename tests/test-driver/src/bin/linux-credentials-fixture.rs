//! Synthetic failure/interrupt payload. Only the disposable Linux integration tests copy it.
#[cfg(target_os = "linux")]
fn main() {
    use std::collections::BTreeSet;
    use std::path::PathBuf;
    use std::time::Duration;
    let arguments: Vec<_> = std::env::args().collect();
    if arguments.iter().any(|arg| arg == "--list") {
        for name in [
            "native_disposable_roundtrip",
            "native_duplicate_store_preserves_original",
            "native_owner_and_key_id_isolation",
            "native_malformed_values_rejected",
            "native_persists_across_process",
            "native_linux_unavailable_bus_rejects_access",
            "native_linux_prepare_locked_item",
            "native_linux_locked_collection_rejects_access",
            "native_linux_cleanup_locked_item",
        ] {
            println!("provider::tests::{name}: test");
        }
        return;
    }
    assert_eq!(std::env::var("ODE_NATIVE_TEST_PRIVATE_SESSION").unwrap(), "1");
    for key in [
        "DISPLAY",
        "WAYLAND_DISPLAY",
        "DBUS_STARTER_ADDRESS",
        "GNOME_KEYRING_CONTROL",
        "GNOME_KEYRING_PID",
    ] {
        assert!(std::env::var_os(key).is_none());
    }
    let config: serde_json::Value = serde_json::from_slice(
        &std::fs::read(std::env::current_exe().unwrap().with_extension("json")).unwrap(),
    )
    .unwrap();
    let session = unsafe { libc::getppid() } as u32;
    let raw = std::fs::read_to_string(format!("/proc/{session}/stat")).unwrap();
    let supervisor: u32 = raw
        .rsplit_once(')')
        .unwrap()
        .1
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let mut pids = BTreeSet::from([session, supervisor]);
    for pid in [session, supervisor] {
        if let Ok(children) = std::fs::read_to_string(format!("/proc/{pid}/task/{pid}/children")) {
            pids.extend(
                children
                    .split_whitespace()
                    .filter_map(|value| value.parse::<u32>().ok())
                    .filter(|value| *value != std::process::id()),
            );
        }
    }
    let observation = PathBuf::from(config["observation"].as_str().unwrap());
    std::fs::write(observation, serde_json::to_vec(&serde_json::json!({"pids":pids})).unwrap())
        .unwrap();
    if config["mode"] == "daemon-exit" {
        return;
    }
    if config["mode"] == "daemon-ignore" {
        unsafe {
            libc::signal(libc::SIGTERM, libc::SIG_IGN);
        }
        loop {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    if config["mode"] == "interrupt" {
        unsafe {
            libc::signal(libc::SIGINT, libc::SIG_IGN);
        }
        loop {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    println!("synthetic-linux-keyring-secret-canary");
    eprintln!("synthetic-linux-keyring-unknown-error-canary");
    std::process::exit(1);
}
#[cfg(not(target_os = "linux"))]
fn main() {
    std::process::exit(1);
}
