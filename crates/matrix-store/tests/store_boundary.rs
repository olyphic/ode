//! Exercise the public production opener rather than application-internal configuration.
use matrix_sdk::ruma::{device_id, user_id};
use matrix_sdk_crypto::OlmMachineBuilder;
use matrix_sdk_crypto::store::CryptoStore;
use matrix_sdk_sqlite::SqliteCryptoStore;
use ode_matrix_store::{StorePaths, open};

#[tokio::test]
async fn rejected_key_or_account_does_not_initialize_other_stores_or_replace_crypto() {
    let directory = tempfile::tempdir().unwrap();
    let mut paths = StorePaths {
        user_id: user_id!("@owner:example.org").to_owned(),
        sqlite_dir: directory.path().join("sqlite"),
        sqlite_cache_dir: directory.path().join("cache"),
    };
    let key = [31; 32];
    let crypto = SqliteCryptoStore::open_encrypted(&paths.sqlite_dir, &key, &paths.user_id)
        .await
        .unwrap();
    let machine = OlmMachineBuilder::new(&paths.user_id, device_id!("STORE_BOUNDARY"))
        .with_crypto_store(crypto.clone())
        .build()
        .await
        .unwrap();
    let identity = machine.identity_keys();
    drop(machine);
    crypto.close().await.unwrap();
    drop(crypto);
    let database = paths.sqlite_dir.join("matrix-sdk-crypto.sqlite3");
    let before = std::fs::read(&database).unwrap();

    assert!(open(&paths, &[32; 32]).await.is_err());
    assert!(!paths.sqlite_cache_dir.exists());
    assert!(std::fs::read(&database).unwrap() == before, "wrong key changed crypto bytes");

    paths.user_id = user_id!("@other:example.org").to_owned();
    assert!(open(&paths, &key).await.is_err());
    assert!(!paths.sqlite_cache_dir.exists());
    paths.user_id = user_id!("@owner:example.org").to_owned();
    // A valid-key open may checkpoint SQLite metadata. Check the saved identity rather than
    // requiring a byte-identical database after the rejected account lookup.
    let restored = SqliteCryptoStore::open_encrypted(&paths.sqlite_dir, &key, &paths.user_id)
        .await
        .unwrap();
    assert_eq!(restored.load_account().await.unwrap().unwrap().identity_keys(), identity);
    restored.close().await.unwrap();
    drop(restored);

    let store = open(&paths, &key).await.unwrap();
    let client = matrix_sdk::Client::builder()
        .homeserver_url("http://localhost:1")
        .store_config(store)
        .build()
        .await
        .unwrap();
    client.media_store().close().await.unwrap();
}
