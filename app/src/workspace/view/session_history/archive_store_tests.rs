use super::*;

#[test]
fn archive_store_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nested/archived.json");
    let mut store = ArchiveStore::default();
    store.set("a", true);
    store.set("b", true);
    store.set("a", false);
    store.save(&path).unwrap();

    let loaded = ArchiveStore::load(&path);
    assert!(loaded.contains("b"));
    assert!(!loaded.contains("a"));
    assert_eq!(loaded, store);
}

#[test]
fn archive_store_missing_file_is_empty() {
    let dir = tempfile::tempdir().unwrap();
    let loaded = ArchiveStore::load(&dir.path().join("absent.json"));
    assert_eq!(loaded.ids().count(), 0);
}

#[test]
fn archive_store_malformed_file_is_empty() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("archived.json");
    fs::write(&path, "{not json").unwrap();
    assert_eq!(ArchiveStore::load(&path).ids().count(), 0);
}

#[cfg(unix)]
#[test]
fn archive_store_file_is_private() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("archived.json");
    ArchiveStore::default().save(&path).unwrap();
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
}
