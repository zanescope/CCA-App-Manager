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
            #[cfg(target_os = "macos")]
            let root = base.data_dir();
            #[cfg(not(target_os = "macos"))]
            let root = base.config_dir();
            self.code_cache = CodeCache::profiles(root);
        }
        self
    }
    pub(super) fn clear_client_code_cache(&self, target: &InstallTargetFiles) {
        self.code_cache.clear(&target.app);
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
