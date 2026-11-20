//! Opt-in tests of the real, target-native backend. No test uses a production account identifier.
use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use super::*;

const OWNER_PREFIX: &str = "ode-native-test-";

fn random_key() -> Zeroizing<[u8; 32]> {
    super::super::random::<32>().expect("secure test randomness")
}

fn identity() -> (String, String) {
    (
        format!("{OWNER_PREFIX}{}", hex(super::super::random::<16>().unwrap().as_slice())),
        hex(super::super::random::<16>().unwrap().as_slice()),
    )
}

fn require_disposable(owner: &str, key_id: &str) {
    let suffix = owner
        .strip_prefix(OWNER_PREFIX)
        .expect("only disposable native-test owners");
    assert!(suffix.len() == 32 && suffix.bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert!(key_id.len() == 32 && key_id.bytes().all(|byte| byte.is_ascii_hexdigit()));
    // Real vault owners are exactly 64 hexadecimal characters; this namespace cannot collide.
    assert!(!owner.bytes().all(|byte| byte.is_ascii_hexdigit()));
}

struct Disposable {
    owner: String,
    key_id: String,
    credential: Entry,
    cleanup: bool,
}

impl Disposable {
    fn new() -> Self {
        let (owner, key_id) = identity();
        Self::with_identity(owner, key_id)
    }

    fn with_identity(owner: String, key_id: String) -> Self {
        require_disposable(&owner, &key_id);
        let credential =
            entry(&owner, &key_id).expect("native test credential store must be available");
        assert!(
            matches!(credential.get_password(), Err(keyring_core::Error::NoEntry)),
            "refusing to touch any existing credential"
        );
        Self { owner, key_id, credential, cleanup: true }
    }

    fn store(&self, key: &[u8; 32]) -> Result<(), SecretError> {
        NativeProvider.store(&self.owner, &self.key_id, key)
    }

    fn load(&self) -> Result<Zeroizing<[u8; 32]>, SecretError> {
        NativeProvider.load(&self.owner, &self.key_id)
    }

    fn delete_and_confirm(&self) {
        self.credential
            .delete_credential()
            .expect("delete disposable native credential");
        assert!(matches!(self.load(), Err(SecretError::MissingKey)));
    }
}

impl Drop for Disposable {
    fn drop(&mut self) {
        // Runs during unwinding too. Never enumerate credentials or delete outside our namespace.
        if self.cleanup {
            let _ = self.credential.delete_credential();
        }
    }
}

#[test]
#[ignore = "writes only disposable credentials; requires an unlocked native credential store"]
fn native_disposable_roundtrip() {
    let credential = Disposable::new();
    assert!(matches!(credential.load(), Err(SecretError::MissingKey)));
    let key = random_key();
    credential.store(&key).unwrap();
    assert!(credential.load().unwrap().as_ref() == key.as_ref(), "native key roundtrip");
    #[cfg(target_os = "windows")]
    assert_eq!(
        credential
            .credential
            .get_attributes()
            .unwrap()
            .get("persistence")
            .map(String::as_str),
        Some("Local")
    );
    credential.delete_and_confirm();
}

#[test]
#[ignore = "writes only disposable credentials; requires an unlocked native credential store"]
fn native_duplicate_store_preserves_original() {
    let credential = Disposable::new();
    let original = random_key();
    credential.store(&original).unwrap();
    assert!(matches!(credential.store(&random_key()), Err(SecretError::InvalidData)));
    assert!(
        credential.load().unwrap().as_ref() == original.as_ref(),
        "duplicate store must never overwrite an existing key"
    );
    credential.delete_and_confirm();
}

#[test]
#[ignore = "writes only disposable credentials; requires an unlocked native credential store"]
fn native_owner_and_key_id_isolation() {
    let first = Disposable::new();
    let (_, second_id) = identity();
    let second = Disposable::with_identity(first.owner.clone(), second_id);
    let (third_owner, _) = identity();
    let third = Disposable::with_identity(third_owner, first.key_id.clone());
    let keys = [random_key(), random_key(), random_key()];
    for (credential, key) in [&first, &second, &third].into_iter().zip(&keys) {
        credential.store(key).unwrap();
    }
    for (credential, key) in [&first, &second, &third].into_iter().zip(&keys) {
        assert!(
            credential.load().unwrap().as_ref() == key.as_ref(),
            "owner and key ID independently scope a key"
        );
    }
    second.delete_and_confirm();
    assert!(first.load().unwrap().as_ref() == keys[0].as_ref());
    assert!(third.load().unwrap().as_ref() == keys[2].as_ref());
    first.delete_and_confirm();
    third.delete_and_confirm();
}

#[test]
#[ignore = "writes only disposable credentials; requires an unlocked native credential store"]
fn native_malformed_values_rejected() {
    let credential = Disposable::new();
    for value in [
        "short".to_owned(),
        "g".repeat(64),
        "0".repeat(63),
        "0".repeat(65),
    ] {
        credential.credential.set_password(&value).unwrap();
        assert!(matches!(credential.load(), Err(SecretError::InvalidData)));
        assert!(matches!(credential.store(&random_key()), Err(SecretError::InvalidData)));
        assert!(
            credential.credential.get_password().unwrap() == value,
            "malformed saved values must not be replaced"
        );
    }
    credential.delete_and_confirm();
}

fn child_command(name: &str) -> Command {
    let path = module_path!().split_once("::").expect("test module path").1;
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args([
        "--ignored",
        "--exact",
        "--nocapture",
        &format!("{path}::{name}"),
    ]);
    command.env("ODE_NATIVE_CHILD_PROBE", "1");
    // Neither upstream tracing nor a failed assertion may spill synthetic key data to the caller.
    command.stdout(Stdio::piped()).stderr(Stdio::null());
    command
}

fn finish_child(mut child: Child) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success(), "native credential child process failed");
            let mut output = Zeroizing::new(Vec::new());
            child.stdout.take().unwrap().take(4096).read_to_end(&mut output).unwrap();
            assert!(
                output
                    .windows(b"ODE_NATIVE_CHILD_VERIFIED".len())
                    .any(|bytes| bytes == b"ODE_NATIVE_CHILD_VERIFIED"),
                "the exact native child probe must actually execute"
            );
            return;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("native credential child process exceeded 30 seconds");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
#[ignore = "writes only disposable credentials; requires an unlocked native credential store"]
fn native_persists_across_process() {
    let credential = Disposable::new();
    let key = random_key();
    credential.store(&key).unwrap();
    let expected = Zeroizing::new(hex(key.as_ref()));
    #[derive(serde::Serialize)]
    struct Probe<'a> {
        owner: &'a str,
        key_id: &'a str,
        expected: &'a str,
    }
    let input = Zeroizing::new(
        serde_json::to_vec(&Probe {
            owner: &credential.owner,
            key_id: &credential.key_id,
            expected: &expected,
        })
        .unwrap(),
    );
    let mut child = child_command("native_child_probe").stdin(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(&input).unwrap();
    finish_child(child);
    credential.delete_and_confirm();
}

#[test]
#[ignore = "helper invoked with piped key data only by native_persists_across_process"]
fn native_child_probe() {
    if std::env::var_os("ODE_NATIVE_CHILD_PROBE").is_none() {
        return;
    }
    #[derive(serde::Deserialize)]
    struct Probe<'a> {
        owner: &'a str,
        key_id: &'a str,
        expected: &'a str,
    }
    let mut bytes = Zeroizing::new(Vec::new());
    std::io::stdin().take(4097).read_to_end(&mut bytes).unwrap();
    assert!(bytes.len() <= 4096, "bounded native credential child input");
    let probe: Probe<'_> = serde_json::from_slice(&bytes).expect("valid child input");
    require_disposable(probe.owner, probe.key_id);
    assert!(
        probe.expected.len() == 64 && probe.expected.bytes().all(|byte| byte.is_ascii_hexdigit())
    );
    let key = NativeProvider.load(probe.owner, probe.key_id).expect("native child read");
    assert!(
        Zeroizing::new(hex(key.as_ref())).as_str() == probe.expected,
        "native credential must persist across processes"
    );
    println!("ODE_NATIVE_CHILD_VERIFIED");
}

#[cfg(target_os = "linux")]
#[derive(serde::Deserialize, serde::Serialize)]
struct LockedItem {
    owner: String,
    key_id: String,
}

#[cfg(target_os = "linux")]
fn locked_metadata_path() -> std::path::PathBuf {
    assert_eq!(
        std::env::var("ODE_NATIVE_TEST_PRIVATE_SESSION").as_deref(),
        Ok("1"),
        "requires the driver's disposable HOME and D-Bus session"
    );
    std::env::var_os("ODE_NATIVE_TEST_LOCKED_ITEM")
        .expect("disposable locked-item metadata path")
        .into()
}

#[cfg(target_os = "linux")]
fn locked_item() -> LockedItem {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let path = locked_metadata_path();
    assert_eq!(std::fs::symlink_metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .unwrap();
    let mut bytes = Vec::new();
    file.take(4097).read_to_end(&mut bytes).unwrap();
    assert!(bytes.len() <= 4096);
    let item: LockedItem = serde_json::from_slice(&bytes).unwrap();
    require_disposable(&item.owner, &item.key_id);
    item
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "prepares only a disposable item in the isolated Linux driver before it locks the collection"]
fn native_linux_prepare_locked_item() {
    use std::os::unix::fs::OpenOptionsExt;
    let path = locked_metadata_path();
    let mut metadata = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .unwrap();
    let mut credential = Disposable::new();
    let key = random_key();
    credential.store(&key).unwrap();
    assert!(credential.load().unwrap().as_ref() == key.as_ref());
    serde_json::to_writer(&mut metadata, &LockedItem {
        owner: credential.owner.clone(),
        key_id: credential.key_id.clone(),
    })
    .unwrap();
    metadata.sync_all().unwrap();
    // The locked test and post-unlock cleanup run in separate processes in this private session.
    credential.cleanup = false;
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "deletes only the isolated Linux driver's disposable item after collection unlock"]
fn native_linux_cleanup_locked_item() {
    let item = locked_item();
    entry(&item.owner, &item.key_id).unwrap().delete_credential().unwrap();
    assert!(matches!(NativeProvider.load(&item.owner, &item.key_id), Err(SecretError::MissingKey)));
    std::fs::remove_file(locked_metadata_path()).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "starts an isolated child using an unavailable D-Bus socket"]
fn native_linux_unavailable_bus_rejects_access() {
    let (owner, _) = identity();
    let invalid_bus = format!("unix:path=/tmp/{owner}.missing-dbus");
    let child = child_command("native_linux_unavailable_bus_child_probe")
        .env("DBUS_SESSION_BUS_ADDRESS", invalid_bus)
        .stdin(Stdio::null())
        .spawn()
        .unwrap();
    finish_child(child);
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "helper invoked only by native_linux_unavailable_bus_rejects_access"]
fn native_linux_unavailable_bus_child_probe() {
    if std::env::var_os("ODE_NATIVE_CHILD_PROBE").is_none() {
        return;
    }
    let (owner, key_id) = identity();
    assert!(matches!(NativeProvider.load(&owner, &key_id), Err(SecretError::KeyringUnavailable)));
    assert!(matches!(
        NativeProvider.store(&owner, &key_id, &random_key()),
        Err(SecretError::KeyringUnavailable)
    ));
    println!("ODE_NATIVE_CHILD_VERIFIED");
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires an isolated locked default Secret Service collection with prompts denied"]
fn native_linux_locked_collection_rejects_access() {
    assert_eq!(
        std::env::var("ODE_NATIVE_TEST_LOCKED_COLLECTION").as_deref(),
        Ok("1"),
        "run only through the isolated native Linux driver"
    );
    let saved = locked_item();
    assert!(
        matches!(
            NativeProvider.load(&saved.owner, &saved.key_id),
            Err(SecretError::KeyringUnavailable)
        ),
        "an existing locked item must be unavailable, never treated as a missing key"
    );
    let (owner, key_id) = identity();
    let credential = Disposable::with_identity(owner, key_id);
    assert!(
        matches!(credential.store(&random_key()), Err(SecretError::KeyringUnavailable)),
        "a locked keyring must not fall back or appear to save a key"
    );
    assert!(matches!(credential.load(), Err(SecretError::MissingKey)));
}
