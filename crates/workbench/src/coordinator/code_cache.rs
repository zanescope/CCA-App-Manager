//! Narrow post-commit capability. Register only the Electron bytecode leaf,
//! separate from the install/config allowlist. An embedded coordinator has no
//! ambient right to clear the current user's desktop caches.
use super::*;

#[derive(Default)]
pub(super) struct CodeCache(Vec<(&'static str, PathBuf)>);

impl CodeCache {
    fn profiles(root: &Path) -> Self {
        Self(
            [
                ("codex", "Codex"),
                ("claude", "Claude"),
                ("claude", "Claude-3p"),
                ("antigravity", "Antigravity"),
                ("antigravity", "Antigravity IDE"),
            ]
            .into_iter()
            .map(|(app, name)| (app, root.join(name).join("Code Cache")))
            .collect(),
        )
    }
    #[cfg(any(windows, test))]
    fn windows_profiles(roaming: &Path, local: &Path) -> Self {
        let mut profiles = Self::profiles(roaming);
        for (client, leaf) in [
            ("claude", "Claude-3p"),
            ("antigravity", "Antigravity"),
            ("antigravity", "Antigravity IDE"),
        ] {
            profiles
                .0
                .push((client, local.join(leaf).join("Code Cache")));
        }
        profiles
    }

    #[cfg(any(windows, test))]
    fn register_package(&mut self, local: &Path, client: &'static str, family: &str) {
        let Some((package, publisher)) = family.split_once('_') else {
            return;
        };
        let names: &[&str] = match client {
            "claude" if package.eq_ignore_ascii_case("Claude") => &["Claude", "Claude-3p"],
            "codex" if package.eq_ignore_ascii_case("OpenAI.Codex") => &["Codex"],
            _ => return,
        };
        if publisher.len() != 13 || !publisher.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
            return;
        }
        let root = local.join("Packages").join(family).join("LocalCache");
        for name in names {
            self.0
                .push((client, root.join("Roaming").join(name).join("Code Cache")));
        }
        if client == "claude" {
            self.0
                .push((client, root.join("Local/Claude-3p/Code Cache")));
        }
    }
    fn clear(&self, app: &str) {
        for (client, cache) in &self.0 {
            if *client != app || !cache.exists() {
                continue;
            }
            let allowed = tx_engine::checked_path(cache).is_ok()
                && fs_guard::is_symlink_or_reparse(cache).is_ok_and(|redirect| !redirect);
            if !allowed || tx_engine::remove_tree_no_links(cache).is_err() {
                eprintln!("未清理 {app} 代码缓存，路径不可用或文件正被占用。");
            }
        }
    }
}
impl OperationCoordinator {
    pub fn with_client_code_caches(mut self) -> Self {
        if let Some(base) = directories::BaseDirs::new() {
            #[cfg(windows)]
            {
                self.code_cache =
                    CodeCache::windows_profiles(base.data_dir(), base.data_local_dir());
            }
            #[cfg(target_os = "macos")]
            let root = base.data_dir();
            #[cfg(not(any(windows, target_os = "macos")))]
            let root = base.config_dir();
            #[cfg(not(windows))]
            {
                self.code_cache = CodeCache::profiles(root);
            }
        }
        self
    }

    #[cfg(windows)]
    fn store_cache_origin(&self, target: &InstallTargetFiles) -> Option<(&'static str, PathBuf)> {
        let client = match target.app.as_str() {
            "codex" => "codex",
            "claude" => "claude",
            _ => return None,
        };
        if self.code_cache.0.is_empty() {
            return None;
        }
        let (id, state) = self
            .shared_state
            .install_dir_for(&target.install_root)
            .ok()?;
        let path =
            tx_engine::checked_path(&electron_state::store_provenance_path_for_state_dir(&state))
                .ok()?;
        let meta = std::fs::symlink_metadata(&path).ok()?;
        if !meta.is_file() || meta.len() > 64 * 1024 {
            return None;
        }
        let record: electron_state::StoreProvenanceRecord =
            serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        if record.schema_version != 1
            || record.root_id != id
            || record.app != client
            || !tx_engine::is_sha256_hex(&record.blockmap_sha256)
            || record.verified_publisher.trim().is_empty()
        {
            return None;
        }
        let source = tx_engine::checked_path(Path::new(&record.source_root)).ok()?;
        if !source
            .parent()?
            .file_name()?
            .eq_ignore_ascii_case("WindowsApps")
        {
            return None;
        }
        for root in [&source, &target.install_root] {
            let map = tx_engine::checked_path(&root.join("AppxBlockMap.xml")).ok()?;
            if tx_engine::file_sha256_hex(&map).ok()? != record.blockmap_sha256 {
                return None;
            }
        }
        Some((client, source))
    }

    #[cfg(windows)]
    pub(super) fn prepare_store_code_cache(&self, target: &InstallTargetFiles) {
        // Only the selected copy's previously authenticated source can trigger
        // OS discovery. A temporary package or ordinary portable copy cannot.
        if let Some((client, root)) = self.store_cache_origin(target) {
            if client == "codex" {
                let _ = crate::store_family::codex(&root);
            } else {
                let _ = crate::store_family::claude_family(Some(&root));
            }
        }
    }

    pub(super) fn clear_client_code_cache(&self, target: &InstallTargetFiles) {
        self.code_cache.clear(&target.app);
        #[cfg(windows)]
        if let Some((client, root)) = self.store_cache_origin(target) {
            if let (Some(family), Some(base)) = (
                crate::store_family::cached_family(client, &root),
                directories::BaseDirs::new(),
            ) {
                let mut profiles = CodeCache::default();
                profiles.register_package(base.data_local_dir(), client, &family);
                profiles.clear(client);
            }
        }
    }
}

#[test]
fn review_windows_code_cache_only_touches_matching_registered_leaves() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let local = base.join("Local");
    let mut caches = CodeCache::windows_profiles(&base.join("Roaming"), &local);
    let count = caches.0.len();
    caches.register_package(&local, "codex", "OpenAI.CodexPrimaryRuntime_abc1234xyz987");
    caches.register_package(&local, "claude", "Claude_../wrong");
    assert_eq!(caches.0.len(), count);
    caches.register_package(&local, "codex", "OpenAI.Codex_abc1234xyz987");
    caches.register_package(&local, "claude", "Claude_abc1234xyz987");
    assert_eq!(caches.0.len(), count + 4);
    for (_, path) in &caches.0 {
        std::fs::create_dir_all(path).unwrap();
        std::fs::write(path.join("bytecode"), b"stale").unwrap();
        std::fs::write(path.parent().unwrap().join("Preferences"), b"preserved").unwrap();
    }
    caches.clear("claude");
    for (client, path) in &caches.0 {
        assert_eq!(path.is_dir(), *client != "claude");
        assert_eq!(
            std::fs::read(path.parent().unwrap().join("Preferences")).unwrap(),
            b"preserved"
        );
    }
}

#[test]
#[cfg(windows)]
fn review_store_cache_source_is_bound_to_the_copy_and_never_accepts_a_temporary_package() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let owner = OperationCoordinator::new(
        crate::SharedStateRoot::with_base_dir(base.join("state")),
        crate::path_guard::PathGuard::empty(),
        crate::audit_store::AuditStore::open(base.join("audit.jsonl")),
        "fixture",
    )
    .with_client_code_caches();
    let source = base.join("WindowsApps/Claude_1.2.3.4_x64__abc1234xyz987");
    let temporary = base.join("temporary");
    let copy = base.join("selected");
    let other = base.join("other");
    for path in [&source, &temporary, &copy, &other] {
        std::fs::create_dir_all(path).unwrap();
        std::fs::write(path.join("AppxBlockMap.xml"), b"bound").unwrap();
    }
    let target = |root: &Path| InstallTargetFiles {
        app: "claude".into(),
        install_root: root.to_owned(),
        primary_asar: root.join("app.asar"),
        secondary_asar: None,
        exe_path: None,
        explicit_app_version: None,
    };
    let write = |root: &Path, from: &Path| {
        let lock = owner
            .shared_state
            .try_acquire_lock(root, "fixture", "cache", "test")
            .unwrap();
        electron_state::write_store_provenance(
            &lock,
            &electron_state::StoreProvenanceRecord {
                schema_version: 1,
                root_id: tx_engine::canonical_install_root_id(&copy).unwrap().1,
                app: "claude".into(),
                source_root: from.display().to_string(),
                blockmap_sha256: tx_engine::sha256_hex(b"bound"),
                verified_publisher: "fixture".into(),
                recorded_at: "fixture".into(),
            },
        )
        .unwrap();
    };
    assert!(owner.store_cache_origin(&target(&copy)).is_none());
    write(&copy, &temporary);
    assert!(owner.store_cache_origin(&target(&copy)).is_none());
    write(&copy, &source);
    assert_eq!(
        owner.store_cache_origin(&target(&copy)),
        Some(("claude", source.clone()))
    );
    assert!(crate::store_family::cached_family("claude", &source).is_none());
    write(&other, &source);
    assert!(owner.store_cache_origin(&target(&other)).is_none());
    std::fs::write(source.join("AppxBlockMap.xml"), b"changed").unwrap();
    assert!(owner.store_cache_origin(&target(&copy)).is_none());
}

#[test]
#[cfg(windows)]
fn review_windows_cache_registration_covers_local_electron_profiles() {
    let temp = tempfile::tempdir().unwrap();
    let owner = OperationCoordinator::new(
        crate::SharedStateRoot::with_base_dir(temp.path().join("state")),
        crate::path_guard::PathGuard::empty(),
        crate::audit_store::AuditStore::open(temp.path().join("audit.jsonl")),
        "fixture",
    )
    .with_client_code_caches();
    let dirs = directories::BaseDirs::new().unwrap();
    for (client, folder) in [("claude", "Claude-3p"), ("antigravity", "Antigravity")] {
        let expected = dirs.data_local_dir().join(folder).join("Code Cache");
        assert!(owner
            .code_cache
            .0
            .iter()
            .any(|(app, path)| *app == client && *path == expected));
    }
}

#[test]
fn code_cache_clears_only_the_requested_client_bytecode() {
    use std::fs;
    let tmp = tempfile::tempdir().unwrap();
    let roots = CodeCache::profiles(tmp.path());
    for (_, leaf) in &roots.0 {
        fs::create_dir_all(leaf).unwrap();
        fs::write(leaf.join("entry"), b"stale").unwrap();
        fs::write(leaf.parent().unwrap().join("Preferences"), b"preserve").unwrap();
    }
    roots.clear("claude");
    for (app, leaf) in &roots.0 {
        assert_eq!(leaf.exists(), *app != "claude");
        assert_eq!(
            fs::read(leaf.parent().unwrap().join("Preferences")).unwrap(),
            b"preserve"
        );
    }
}
