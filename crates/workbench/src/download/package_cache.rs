//! A rebuildable, content-addressed package index. Slot leases precede the
//! index lock. While holding the index lock only try other slots, never wait.
use super::*;
use std::{collections::BTreeMap, fs::File};
use tx_engine::SharedStateRoot;

const CAPACITY: u64 = 1_500_000_000;
const PER_CLIENT: usize = 3;

#[derive(Serialize, Deserialize)]
struct Stamp {
    client: String,
    used: u64,
}

pub(crate) fn pin_archive(path: &Path) -> Result<File, WorkbenchError> {
    let path = tx_engine::checked_path(path)?;
    // Windows keeps an immutable read handle without waiting on a file lock.
    #[cfg(windows)]
    let file = crate::installer_trust::lock_installer(&path)?;
    #[cfg(not(windows))]
    let file = File::open(path)?;
    #[cfg(not(windows))]
    file.try_lock_shared()
        .map_err(|_| WorkbenchError::precondition("安装包正在清理，请重新选择版本。"))?;
    Ok(file)
}

pub(crate) fn pin_cached(
    shared: &SharedStateRoot,
    path: &Path,
) -> Result<Option<File>, WorkbenchError> {
    let path = tx_engine::checked_path(path)?;
    if path.extension().is_some_and(|e| e == "verified")
        && path.parent()
            == Some(tx_engine::checked_path(&shared.base_dir().join("downloads"))?.as_path())
    {
        return pin_archive(&path).map(Some);
    }
    Ok(None)
}

pub(crate) fn touch(
    shared: &SharedStateRoot,
    flavor: &str,
    client: &str,
    id: &str,
) -> Result<(), WorkbenchError> {
    remember(shared, flavor, client, id, CAPACITY, PER_CLIENT)
}

fn remember(
    shared: &SharedStateRoot,
    flavor: &str,
    client: &str,
    id: &str,
    budget: u64,
    count: usize,
) -> Result<(), WorkbenchError> {
    maintain(shared, flavor, Some((client, id)), budget, count)
}

// Only the production lifecycle and completed transfers invoke maintenance.
// A preview, an inventory read and a scan never write an index or expire an item.
impl OperationCoordinator {
    pub fn maintain_download_cache(&self) -> Result<(), WorkbenchError> {
        self.replacement_tickets.expire();
        self.manager_updates.expire();
        maintain(
            &self.shared_state,
            &self.flavor_id,
            None,
            CAPACITY,
            PER_CLIENT,
        )
    }
}

fn maintain(
    shared: &SharedStateRoot,
    flavor: &str,
    hit: Option<(&str, &str)>,
    budget: u64,
    count: usize,
) -> Result<(), WorkbenchError> {
    if hit.is_some_and(|(_, id)| !is_sha256_hex(id)) {
        return Err(WorkbenchError::precondition("安装包摘要无效。"));
    }
    let root = tx_engine::checked_path(&shared.base_dir().join("downloads"))?;
    if hit.is_none() && !root.try_exists()? {
        return Ok(());
    }
    let tx = next_tx_id("cache");
    let _index = shared.acquire_lock_waiting_for(&root, flavor, &tx, "package-lru", |_| true)?;
    let index = tx_engine::checked_path(&root.join("package-lru.json"))?;
    let mut book: BTreeMap<String, Stamp> = if index.try_exists()? {
        let meta = fs::symlink_metadata(&index)?;
        if !meta.is_file() || meta.len() > 2 * 1024 * 1024 {
            return Err(WorkbenchError::precondition("安装包缓存索引无法读取。"));
        }
        serde_json::from_slice(&fs::read(&index)?).unwrap_or_default()
    } else {
        BTreeMap::new()
    };
    let mut sizes = BTreeMap::new();
    for item in fs::read_dir(&root)? {
        let item = item?;
        let name = item.file_name();
        let Some(hash) = name
            .to_str()
            .and_then(|n| n.strip_suffix(".verified"))
            .filter(|h| is_sha256_hex(h) && h.bytes().all(|b| !b.is_ascii_uppercase()))
        else {
            continue;
        };
        let meta = match fs::symlink_metadata(item.path()) {
            Ok(m) => m,
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        };
        if meta.is_file() && !metadata_is_link(&meta) {
            sizes.insert(hash.to_owned(), meta.len());
            book.entry(hash.to_owned()).or_insert_with(|| Stamp {
                client: String::new(),
                used: 0,
            });
        }
    }
    book.retain(|h, _| sizes.contains_key(h));
    let protected = if let Some((client, id)) = hit {
        if !sizes.contains_key(id) {
            return Err(WorkbenchError::precondition("已校验的安装包不存在。"));
        }
        let client = crate::installer_trust::desktop_client(client).unwrap_or(client);
        let last = book.values().map(|e| e.used).max().unwrap_or(0);
        book.insert(
            id.to_owned(),
            Stamp {
                client: client.to_owned(),
                used: last.saturating_add(1),
            },
        );
        Some(id)
    } else {
        None
    };
    let before = book.len();
    let mut candidates = book
        .keys()
        .filter(|k| Some(k.as_str()) != protected)
        .cloned()
        .collect::<Vec<_>>();
    candidates.sort_by_key(|hash| book[hash].used);
    let mut total = sizes.values().fold(0u64, |sum, n| sum.saturating_add(*n));
    // Clear a client's excess before considering the global budget. A busy
    // download or a reviewed installation may temporarily exceed the quota.
    for local in [true, false] {
        for hash in &candidates {
            let Some(entry) = book.get(hash) else {
                continue;
            };
            if local {
                if entry.client.is_empty()
                    || book.values().filter(|s| s.client == entry.client).count() <= count
                {
                    continue;
                }
            } else if total <= budget {
                break;
            }
            let Ok(_slot) = shared.try_acquire_lock(&root.join(hash), flavor, &tx, "package-evict")
            else {
                continue;
            };
            let candidate = root.join(format!("{hash}.verified"));
            let Ok(meta) = fs::symlink_metadata(&candidate) else {
                continue;
            };
            if !meta.is_file() || metadata_is_link(&meta) || meta.len() != sizes[hash] {
                continue;
            }
            #[cfg(windows)]
            let _lease = {
                use std::os::windows::fs::OpenOptionsExt;
                // FILE_SHARE_DELETE only. Any reader wins without an exclusive
                // byte range lock disturbing a concurrent digest check.
                let Ok(lease) = File::options().read(true).share_mode(4).open(&candidate) else {
                    continue;
                };
                lease
            };
            #[cfg(not(windows))]
            let _lease = {
                let Ok(lease) = File::open(&candidate) else {
                    continue;
                };
                if lease.try_lock().is_err() {
                    continue;
                }
                lease
            };
            if fs::remove_file(&candidate).is_err() {
                continue;
            }
            total = total.saturating_sub(meta.len());
            book.remove(hash);
            let receipt = root.join(format!("{hash}.release.json"));
            if fs::symlink_metadata(&receipt).is_ok_and(|m| m.is_file() && !metadata_is_link(&m)) {
                fs::remove_file(&receipt)?;
            }
        }
    }
    if hit.is_some() || before != book.len() {
        tx_engine::write_atomic_json(&index, &book, &tx)?;
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::SharedStateRoot;

    #[test]
    fn lru_retains_active_and_reviewed_packages_and_never_consumes_partial_files() {
        let tmp = tempfile::tempdir().unwrap();
        let root = SharedStateRoot::with_base_dir(tmp.path().to_owned());
        let downloads = tmp.path().join("downloads");
        fs::create_dir(&downloads).unwrap();
        let file = |id: &str| downloads.join(format!("{}.verified", id.repeat(64)));
        let put = |id: &str, client: &str| {
            fs::write(file(id), [42u8; 4]).unwrap();
            remember(&root, "fixture", client, &id.repeat(64), 12, 2).unwrap();
        };
        fs::write(downloads.join("keep.part"), "partial").unwrap();
        fs::write(downloads.join("notes.verified"), "not an artifact").unwrap();
        put("a", "codex-desktop");
        put("b", "codex-desktop");
        let pin = pin_archive(&file("a")).unwrap();
        put("c", "codex-desktop");
        assert!(file("a").exists() && file("c").exists() && !file("b").exists());
        let _slot = root
            .try_acquire_lock(
                &downloads.join("c".repeat(64)),
                "other",
                "test",
                "catalog-download",
            )
            .unwrap();
        put("d", "claude-desktop");
        put("e", "antigravity-desktop");
        assert!(!file("d").exists());
        assert!(file("c").exists() && file("a").exists());
        drop(pin);
        put("f", "claude-desktop");
        assert!(!file("a").exists());
        assert_eq!(fs::read(downloads.join("keep.part")).unwrap(), b"partial");
        assert_eq!(
            fs::read(downloads.join("notes.verified")).unwrap(),
            b"not an artifact"
        );
    }

    #[test]
    fn over_budget_while_leased_is_reclaimed_after_release_without_a_new_download() {
        let tmp = tempfile::tempdir().unwrap();
        let root = SharedStateRoot::with_base_dir(tmp.path().to_owned());
        let downloads = tmp.path().join("downloads");
        fs::create_dir(&downloads).unwrap();
        let a = downloads.join(format!("{}.verified", "a".repeat(64)));
        let b = downloads.join(format!("{}.verified", "b".repeat(64)));
        fs::write(&a, [1u8; 5]).unwrap();
        fs::write(&b, [2u8; 5]).unwrap();
        let pin = pin_archive(&a).unwrap();
        let slot = root
            .try_acquire_lock(
                &downloads.join("b".repeat(64)),
                "suite",
                "test",
                "catalog-download",
            )
            .unwrap();
        remember(&root, "suite", "claude-desktop", &"b".repeat(64), 6, 3).unwrap();
        assert!(a.is_file() && b.is_file());
        drop(pin);
        drop(slot);
        maintain(&root, "suite", None, 6, 3).unwrap();
        assert!(!a.exists() && b.exists());
    }

    #[test]
    fn verified_hit_changes_recency_across_restarts() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("downloads");
        fs::create_dir(&path).unwrap();
        for id in ["a", "b", "a", "c"] {
            let file = path.join(format!("{}.verified", id.repeat(64)));
            if !file.exists() {
                fs::write(file, [0u8; 4]).unwrap();
            }
            let root = SharedStateRoot::with_base_dir(tmp.path().to_owned());
            remember(&root, "fixture", "codex-desktop", &id.repeat(64), 8, 3).unwrap();
        }
        assert!(!path.join(format!("{}.verified", "b".repeat(64))).exists());
        assert!(path.join(format!("{}.verified", "a".repeat(64))).is_file());
    }
}
