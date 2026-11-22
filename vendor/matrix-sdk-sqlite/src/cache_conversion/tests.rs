use super::*;
#[test]
fn unknown_hidden_columns_versions_and_keyed_sources_are_rejected_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("plain");
    let db = Connection::open(&src).unwrap();
    let plan = CacheStoreKind::Media.plan();
    for t in plan.tables {
        db.execute_batch(t.create_sql).unwrap();
    }
    db.execute("INSERT INTO kv(key,value)VALUES('version',?)", [vec![2u8]])
        .unwrap();
    db.execute_batch("ALTER TABLE media ADD COLUMN surprise AS (length(data)) VIRTUAL")
        .unwrap();
    drop(db);
    let bytes = fs::read(&src).unwrap();
    assert!(
        create_encrypted_cache(
            CacheStoreKind::Media,
            Some(&src),
            &dir.path().join("encrypted"),
            &[4; 32]
        )
        .is_err()
    );
    assert_eq!(fs::read(&src).unwrap(), bytes);
    let encrypted = dir.path().join("fresh");
    create_encrypted_cache(CacheStoreKind::Media, None, &encrypted, &[4; 32]).unwrap();
    let bytes = fs::read(&encrypted).unwrap();
    assert!(validate_encrypted_cache(CacheStoreKind::Media, &encrypted, &[5; 32]).is_err());
    assert_eq!(fs::read(&encrypted).unwrap(), bytes);
    assert!(
        create_encrypted_cache(
            CacheStoreKind::Media,
            Some(&encrypted),
            &dir.path().join("other"),
            &[4; 32]
        )
        .is_err()
    );
}
#[test]
fn tampered_media_payload_authentication_precedes_sdk_open() {
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("fresh");
    create_encrypted_cache(CacheStoreKind::Media, None, &dest, &[4; 32]).unwrap();
    let db = Connection::open(&dest).unwrap();
    db.execute(
        "INSERT INTO media(uri,format,data,last_access,ignore_policy)VALUES(?1,?2,?3,0,0)",
        (vec![1u8; 32], vec![2u8; 32], b"not-authenticated".as_slice()),
    )
    .unwrap();
    drop(db);
    let bytes = fs::read(&dest).unwrap();
    assert!(validate_encrypted_cache(CacheStoreKind::Media, &dest, &[4; 32]).is_err());
    assert_eq!(fs::read(&dest).unwrap(), bytes);
}
