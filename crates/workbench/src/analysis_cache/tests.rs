use super::*;

#[test]
fn cold_store_and_read_misses_never_create_repair_or_clean_files() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("new-state");
    let root = state.join("js-analysis-cache");
    let store = Store::open(&root).unwrap();
    let key = [4; 32];
    assert!(store.load(&key).is_none());
    assert!(!state.exists());
    let mut dir = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut dir, 0o700);
    dir.recursive(true).create(&root).unwrap();
    let staging = root.join(format!("{PREFIX}abC123456789.tmp"));
    fs::write(&staging, b"unfinished").unwrap();
    assert!(Store::open(&root).unwrap().load(&key).is_none());
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
    assert_eq!(fs::read(&staging).unwrap(), b"unfinished");
    fs::write(root.join("cache.lock"), b"").unwrap();
    assert!(Store::open(&root).unwrap().load(&key).is_none());
    assert_eq!(fs::read_dir(&root).unwrap().count(), 2);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let seal = root.join("seal-v1.key");
        fs::write(&seal, b"damaged").unwrap();
        fs::set_permissions(&seal, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(Store::open(&root).unwrap().load(&key).is_none());
        assert_eq!(fs::read(&seal).unwrap(), b"damaged");
    }
    store.store(&key, b"cached".to_vec());
    assert_eq!(store.load(&key).unwrap(), b"cached");
    assert!(!staging.exists());
}

#[test]
fn duplicate_handle_does_not_extend_the_cache_lock() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(&tmp.path().join("cache")).unwrap();
    let guard = store.lock().unwrap();
    let duplicate = guard.0.try_clone().unwrap();
    assert!(
        store.lock().is_err(),
        "the active owner must stay exclusive"
    );
    drop(guard);
    let next = store.lock().expect("the owner released the cache lock");
    drop(duplicate);
    assert!(store.lock().is_err(), "the next owner still holds the lock");
    drop(next);
    assert!(store.lock().is_ok());
}

#[test]
fn rejects_wrong_keys_corruption_and_lock_contention_then_recovers() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("cache");
    let store = Store::open(&root).unwrap();
    let key = [1; 32];
    let payload = b"private-local-loader-hint".to_vec();
    store.store(&key, payload.clone());
    let path = store.path(&key);
    let ciphertext = fs::read(&path).unwrap();
    assert!(!ciphertext.windows(payload.len()).any(|s| s == payload));
    let other = Store::open(&root).unwrap();
    assert_eq!(other.load(&key).unwrap(), payload);
    let guard = store.lock().unwrap();
    assert!(other.load(&key).is_none());
    other.store(&key, vec![42]);
    drop(guard);
    assert_eq!(store.load(&key).unwrap(), payload);
    fs::copy(&path, store.path(&[2; 32])).unwrap();
    assert!(store.load(&[2; 32]).is_none());
    fs::write(&path, &ciphertext[..ciphertext.len() / 2]).unwrap();
    assert!(store.load(&key).is_none());
    store.store(&key, vec![7]);
    assert_eq!(store.load(&key).unwrap(), [7]);
}

#[test]
fn expiry_invalid_sizes_and_interrupted_staging_are_cleaned_on_write() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("cache");
    let store = Store::open(&root).unwrap();
    let expired = store.path(&[3; 32]);
    store.store(&[3; 32], vec![7]);
    File::options()
        .write(true)
        .open(&expired)
        .unwrap()
        .set_modified(SystemTime::now() - MAX_AGE - Duration::from_secs(10))
        .unwrap();
    assert!(store.load(&[3; 32]).is_none());
    let tmpfile = root.join(format!("{PREFIX}abC123456789.tmp"));
    let foreign = root.join("unrelated.tmp");
    let dir = store.path(&[9; 32]);
    fs::create_dir(&dir).unwrap();
    fs::write(&tmpfile, b"unfinished").unwrap();
    fs::write(&foreign, b"keep").unwrap();
    let too_big = store.path(&[4; 32]);
    File::create(&too_big)
        .unwrap()
        .set_len(MAX_SEALED + 1)
        .unwrap();
    assert!(store.load(&[4; 32]).is_none());
    let maintenance = Store::open(&root).unwrap();
    assert!(too_big.exists() && tmpfile.exists() && expired.exists());
    maintenance.store(&[5; 32], vec![9]);
    assert!(dir.is_dir() && foreign.is_file());
    assert!(!too_big.exists() && !tmpfile.exists() && !expired.exists());
}

#[test]
fn writes_bound_file_count_and_bytes_evicting_the_oldest_first() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(&tmp.path().join("cache")).unwrap();
    drop(store.lock().unwrap());
    for idx in 0..MAX_FILES {
        let file = File::create(store.path(&[idx as u8; 32])).unwrap();
        file.set_len(1).unwrap();
        file.set_modified(SystemTime::now() - Duration::from_secs(60 - idx as u64))
            .unwrap();
    }
    store.store(&[99; 32], vec![1]);
    assert!(!store.path(&[0; 32]).exists());
    assert!(store.path(&[1; 32]).exists());
    for idx in 1..=4 {
        let file = File::create(store.path(&[idx; 32])).unwrap();
        file.set_len(MAX_TOTAL / 4).unwrap();
        file.set_modified(SystemTime::now() - Duration::from_secs(120 - idx as u64))
            .unwrap();
    }
    store.store(&[99; 32], vec![2]);
    assert!(!store.path(&[1; 32]).exists());
    assert!(store.path(&[2; 32]).exists());
    assert_eq!(store.load(&[99; 32]).unwrap(), [2]);
}

#[cfg(unix)]
#[test]
fn refuses_linked_or_public_dirs_and_leaves_link_targets_alone() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("cache");
    let store = Store::open(&root).unwrap();
    let key = [3; 32];
    let external = tmp.path().join("external");
    drop(store.lock().unwrap());
    fs::write(&external, b"original").unwrap();
    symlink(&external, store.path(&key)).unwrap();
    store.store(&key, vec![1]);
    assert!(store.load(&key).is_none());
    assert!(store.path(&key).is_symlink());
    assert_eq!(fs::read(external).unwrap(), b"original");
    let alias = tmp.path().join("alias");
    symlink(&root, &alias).unwrap();
    assert!(Store::open(&alias).is_err());
    Store::open(&root.join("nested")).unwrap();
    assert!(Store::open(&alias.join("nested")).is_err());
    fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(Store::open(&root).is_err());
}

#[cfg(unix)]
#[test]
fn nonprivate_cache_key_disables_persistence_without_touching_other_state() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("analysis");
    let file = root.join("seal-v1.key");
    let protected = ["backups/original", "tx/journal"].map(|entry| temp.path().join(entry));
    for p in &protected {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, b"untouched").unwrap();
    }
    let first = Store::open(&root).unwrap();
    first.store(&[1; 32], vec![1]);
    assert_eq!(first.load(&[1; 32]).unwrap(), [1]);
    drop(first);
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    let next = Store::open(&root).unwrap();
    assert!(next.load(&[1; 32]).is_none());
    next.store(&[2; 32], vec![2]);
    assert!(!next.path(&[2; 32]).exists());
    drop(next);
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    let reopened = Store::open(&root).unwrap();
    assert_eq!(reopened.load(&[1; 32]).unwrap(), [1]);
    for p in &protected {
        assert_eq!(fs::read(p).unwrap(), b"untouched");
    }
}
