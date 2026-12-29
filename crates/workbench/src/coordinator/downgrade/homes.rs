//! Native profile selection and a side-effect-free inventory. Never open live
//! SQLite files through SQLite, even in read-only mode (it can create SHM).
use super::*;
use std::collections::BTreeSet;

const MAX_FILES: usize = 4096;

pub(super) fn client(app: TargetApp) -> Client {
    match app {
        TargetApp::Codex => Client::Codex,
        TargetApp::Claude => Client::ClaudeDesktop,
        TargetApp::Antigravity => Client::Antigravity,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
pub(super) enum Home {
    Codex,
    Desktop,
    DesktopLocal3p,
    DesktopRoaming3p,
    Antigravity,
}

pub(super) struct Scope {
    pub app: TargetApp,
    pub homes: BTreeMap<Home, PathBuf>,
    pub resources: Vec<PathBuf>,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Member {
    pub home: Home,
    pub name: String,
    pub size: u64,
    pub digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selector: Option<Selector>,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub(super) enum Selector {
    Official,
    Profile(String),
    Inactive,
}

fn selector(
    path: &Path,
    name: &str,
    meta: &fs::Metadata,
    hash: &str,
) -> Result<Option<Selector>, WorkbenchError> {
    if !matches!(
        name,
        "claude_desktop_config.json" | "configLibrary/_meta.json"
    ) || meta.len() > 1024 * 1024
    {
        return Ok(None);
    }
    let bytes = zeroize::Zeroizing::new(fs::read(path)?);
    if sha256_hex(&bytes) != hash {
        return Err(changed());
    }
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return Ok(None);
    };
    if name == "claude_desktop_config.json" {
        return Ok((value["deploymentMode"] == "1p").then_some(Selector::Official));
    }
    let Some(id) = value.get("appliedId") else {
        return Ok(None);
    };
    if id.is_null() {
        return Ok(Some(Selector::Inactive));
    }
    let Some(id) = id.as_str().filter(|id| {
        !id.is_empty()
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    }) else {
        return Ok(None);
    };
    let profile = format!("configLibrary/{id}.json");
    Ok(Some(Selector::Profile(profile_key(&profile))))
}

pub(super) fn profile_key(name: &str) -> String {
    if cfg!(any(windows, target_os = "macos")) {
        sha256_hex(name.to_lowercase().as_bytes())
    } else {
        sha256_hex(name.as_bytes())
    }
}

fn hot_journal(path: &Path) -> Result<bool, WorkbenchError> {
    use std::io::Read;
    let Some(meta) = checked_file(path)? else {
        return Ok(false);
    };
    if meta.len() == 0 {
        return Ok(false);
    }
    // PERSIST mode invalidates the 28-byte rollback journal header in
    // place. A partial, unknown or nonzero header remains blocking.
    if meta.len() < 28 {
        return Ok(true);
    }
    let mut header = [0u8; 28];
    fs::File::open(path)?.read_exact(&mut header)?;
    Ok(header != [0; 28])
}

pub(super) fn require_cold_database(db: &Path) -> Result<(), WorkbenchError> {
    let name = db
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(unsafe_path)?;
    if hot_journal(&db.with_file_name(format!("{name}-journal")))? {
        return Err(pending());
    }
    Ok(())
}

// Keep v1 logical names in the manifest. A differently cased WAL belongs
// to this DB only on a volume where both spellings open the same file.
fn sqlite_name(dir: &Path, name: &str) -> Result<Option<String>, WorkbenchError> {
    let logical = name.to_ascii_lowercase();
    if database_for(&logical).is_none()
        && !logical.strip_suffix("-journal").is_some_and(is_database)
    {
        return Ok(None);
    }
    if name != logical {
        let normal = tx_engine::checked_path(&dir.join(&logical))?;
        if !normal.try_exists()? {
            return Ok(None);
        }
        let actual = tx_engine::checked_path(&dir.join(name))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let first = fs::metadata(normal)?;
            let second = fs::metadata(actual)?;
            if (first.dev(), first.ino()) != (second.dev(), second.ino()) {
                return Ok(None);
            }
        }
        #[cfg(not(unix))]
        if normal != actual {
            return Ok(None);
        }
    }
    Ok(Some(logical))
}

#[derive(PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Inventory {
    pub bindings: BTreeMap<Home, String>,
    pub generation: String,
    pub files: Vec<Member>,
}

fn unsafe_path() -> WorkbenchError {
    WorkbenchError::new(ErrorCode::UnsafePath, "配置快照目录或成员路径无效。")
}

pub(super) fn pending() -> WorkbenchError {
    WorkbenchError::precondition("请先完成或恢复进行中的安装、配置切换或快照恢复事务。")
}

fn claude_homes(manager: &OperationCoordinator) -> Result<BTreeMap<Home, PathBuf>, WorkbenchError> {
    let dirs = directories::BaseDirs::new().ok_or_else(unsafe_path)?;
    #[cfg(windows)]
    {
        let local = dirs.data_local_dir();
        let roaming = dirs.data_dir();
        if let Some(root) = manager.active_root("claude").filter(|root| root.read_only) {
            let family =
                crate::store_family::claude_family(Some(&root.path))?.ok_or_else(|| {
                    WorkbenchError::precondition("无法确认 Claude Desktop 商店配置目录。")
                })?;
            let cache = local.join("Packages").join(family).join("LocalCache");
            return Ok(BTreeMap::from([
                (Home::Desktop, cache.join("Roaming/Claude")),
                (Home::DesktopLocal3p, cache.join("Local/Claude-3p")),
                (Home::DesktopRoaming3p, cache.join("Roaming/Claude-3p")),
            ]));
        }
        Ok(BTreeMap::from([
            (Home::Desktop, roaming.join("Claude")),
            (Home::DesktopLocal3p, local.join("Claude-3p")),
            (Home::DesktopRoaming3p, roaming.join("Claude-3p")),
        ]))
    }
    #[cfg(not(windows))]
    {
        let _ = manager;
        #[cfg(target_os = "macos")]
        let base = dirs.data_dir();
        #[cfg(not(target_os = "macos"))]
        let base = dirs.config_dir();
        Ok(BTreeMap::from([
            (Home::Desktop, base.join("Claude")),
            (Home::DesktopRoaming3p, base.join("Claude-3p")),
        ]))
    }
}

fn checked_file(path: &Path) -> Result<Option<fs::Metadata>, WorkbenchError> {
    let path = tx_engine::checked_path(path)?;
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => Ok(Some(meta)),
        Ok(_) => Err(unsafe_path()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn fingerprint(path: &Path) -> Result<Option<String>, WorkbenchError> {
    checked_file(path)?
        .map(|_| tx_engine::file_sha256_hex(path))
        .transpose()
        .map_err(Into::into)
}

pub(super) fn is_database(name: &str) -> bool {
    name.strip_prefix("sqlite/")
        .unwrap_or(name)
        .strip_prefix("state_")
        .and_then(|n| n.strip_suffix(".sqlite"))
        .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
}

fn database_for(name: &str) -> Option<&str> {
    let main = name
        .strip_suffix("-wal")
        .or_else(|| name.strip_suffix("-shm"))
        .unwrap_or(name);
    is_database(main).then_some(main)
}

fn valid_member(home: Home, name: &str) -> bool {
    if name.is_empty()
        || name.len() > 2048
        || name.contains(['\\', ':'])
        || name.chars().any(char::is_control)
        || name
            .split('/')
            .any(|n| n.is_empty() || n == "." || n == ".." || n.ends_with(['.', ' ']))
    {
        return false;
    }
    match home {
        Home::Codex => matches!(name, "config.toml" | "auth.json") || database_for(name).is_some(),
        Home::Antigravity => name == "config.json",
        Home::Desktop | Home::DesktopLocal3p | Home::DesktopRoaming3p => {
            name == "claude_desktop_config.json"
                || (name.starts_with("configLibrary/") && name.split('/').count() <= 18)
        }
    }
}

impl Inventory {
    pub fn counts(&self) -> Result<(u32, u32, u64), WorkbenchError> {
        let size = self
            .files
            .iter()
            .try_fold(0u64, |total, item| total.checked_add(item.size))
            .ok_or_else(invalid)?;
        Ok((
            self.files.len() as u32,
            self.files
                .iter()
                .filter(|file| file.home == Home::Codex && is_database(&file.name))
                .count() as u32,
            size,
        ))
    }

    pub fn validate(&self) -> Result<(), WorkbenchError> {
        if self.files.len() > MAX_FILES || !tx_engine::is_sha256_hex(&self.generation) {
            return Err(invalid());
        }
        let mut keys = BTreeSet::new();
        for file in &self.files {
            if !self.bindings.contains_key(&file.home)
                || !valid_member(file.home, &file.name)
                || !tx_engine::is_sha256_hex(&file.digest)
                || !keys.insert((file.home, file.name.as_str()))
            {
                return Err(invalid());
            }
        }
        for file in self.files.iter().filter(|f| f.home == Home::Codex) {
            if let Some(main) = database_for(&file.name) {
                if !keys.contains(&(file.home, main)) {
                    return Err(invalid());
                }
            }
        }
        Ok(())
    }
}

impl Scope {
    pub(super) fn handoff_resources(&self, manager: &OperationCoordinator) -> Vec<PathBuf> {
        let mut paths = self.resources.clone();
        paths.push(
            manager
                .shared_state
                .base_dir()
                .join("installation-health")
                .join(format!("{}.json", self.app.as_str())),
        );
        paths
    }

    pub fn new(manager: &OperationCoordinator, app: TargetApp) -> Result<Self, WorkbenchError> {
        let homes = match app {
            TargetApp::Codex => {
                let config = manager
                    .codex_config_path
                    .clone()
                    .or_else(adapter_codex::default_codex_config_path)
                    .filter(|p| {
                        p.file_name()
                            .is_some_and(|s| s.eq_ignore_ascii_case("config.toml"))
                    })
                    .ok_or_else(unsafe_path)?;
                let home = config.parent().ok_or_else(unsafe_path)?;
                manager.path_guard.validate_writable_destination(home)?;
                BTreeMap::from([(Home::Codex, home.to_owned())])
            }
            TargetApp::Claude => claude_homes(manager)?,
            TargetApp::Antigravity => BTreeMap::from([(
                Home::Antigravity,
                super::super::connections::antigravity_config_home().ok_or_else(unsafe_path)?,
            )]),
        };
        Self::from_homes(manager, app, homes)
    }

    pub(super) fn from_homes(
        manager: &OperationCoordinator,
        app: TargetApp,
        mut homes: BTreeMap<Home, PathBuf>,
    ) -> Result<Self, WorkbenchError> {
        let shared = tx_engine::checked_path(manager.shared_state.base_dir())?;
        for home in homes.values_mut() {
            manager.path_guard.reject_read_only_overlap(home)?;
            *home = tx_engine::checked_path(home)?;
            if home.parent().is_none()
                || installer::path_contains_or_equals(home, &shared)
                || installer::path_contains_or_equals(&shared, home)
                || (home.try_exists()? && !home.is_dir())
            {
                return Err(unsafe_path());
            }
        }
        let mut resources: Vec<_> = homes.values().cloned().collect();
        resources.push(shared.join("native-products").join(app.as_str()));
        if let Some(root) = manager.active_root(app.as_str()) {
            resources.push(root.path);
        }
        if app == TargetApp::Antigravity {
            resources.push(
                manager
                    .antigravity_portal_route_state_path()
                    .parent()
                    .ok_or_else(unsafe_path)?
                    .to_owned(),
            );
        }
        Ok(Self {
            app,
            homes,
            resources,
        })
    }

    pub fn primary(&self) -> Result<&Path, WorkbenchError> {
        self.homes
            .values()
            .next()
            .map(PathBuf::as_path)
            .ok_or_else(unsafe_path)
    }

    pub fn bindings(&self) -> Result<BTreeMap<Home, String>, WorkbenchError> {
        self.homes
            .iter()
            .map(|(home, path)| Ok((*home, tx_engine::canonical_install_root_id(path)?.1)))
            .collect()
    }

    pub fn target(&self, home: Home, name: &str) -> Result<PathBuf, WorkbenchError> {
        let root = self.homes.get(&home).ok_or_else(unsafe_path)?;
        if !valid_member(home, name) {
            return Err(unsafe_path());
        }
        let target = root.join(name);
        let physical = tx_engine::checked_path(&target)?;
        if physical != target {
            // checked_path has already excluded every redirected ancestor.
            // Accept only the filesystem's actual case inside this exact home.
            let actual = physical.strip_prefix(root).map_err(|_| unsafe_path())?;
            if !cfg!(any(windows, target_os = "macos"))
                || actual
                    .to_str()
                    .is_none_or(|s| s.replace('\\', "/").to_lowercase() != name.to_lowercase())
            {
                return Err(unsafe_path());
            }
        }
        Ok(physical)
    }

    pub fn check_pending(
        &self,
        manager: &OperationCoordinator,
        restore: Option<&str>,
    ) -> Result<Option<TxJournal>, WorkbenchError> {
        let mut interrupted = None;
        for root in &self.resources {
            let (_, dir) = manager.shared_state.install_dir_for(root)?;
            if self.homes.values().any(|home| home == root) {
                ::connections::require_no_pending_switch(&dir, client(self.app))?;
            }
            for file in [
                "active-shared-tx.json",
                "uninstall-tx.json",
                "dir-publish.json",
                "portable-staging.json",
                "native-intent.json",
            ] {
                if tx_engine::checked_path(&dir.join(file))?.try_exists()? {
                    return Err(pending());
                }
            }
            for journal in discover_pending_journals_readonly(&dir)? {
                if root == self.primary()?
                    && restore.is_some_and(|id| owns(&journal, manager, self.app, id))
                    && interrupted.is_none()
                {
                    interrupted = Some(journal);
                } else {
                    return Err(pending());
                }
            }
        }
        Ok(interrupted)
    }

    pub fn generation(&self, manager: &OperationCoordinator) -> Result<String, WorkbenchError> {
        let slot = match self.app {
            TargetApp::Codex => "connection-codex",
            TargetApp::Claude => "connection-claude-desktop",
            TargetApp::Antigravity => "connection-antigravity",
        };
        let mut current = Vec::new();
        for home in self.homes.values() {
            let (_, dir) = manager.shared_state.install_dir_for(home)?;
            current.push(fingerprint(&dir.join(slot).join("current.json"))?);
        }
        if self.app == TargetApp::Antigravity {
            if tx_engine::checked_path(&self.primary()?.join("cca-ag-startup-models.json"))?
                .try_exists()?
            {
                return Err(pending());
            }
            current.push(fingerprint(&manager.antigravity_portal_route_state_path())?);
        }
        digest(&current)
    }

    pub fn inventory(&self, manager: &OperationCoordinator) -> Result<Inventory, WorkbenchError> {
        self.inventory_excluding_stage(manager, None)
    }

    /// At the last commit gate only the exact transaction's staged siblings
    /// are exempt. Every live target, sidecar and hot journal is checked again.
    pub fn inventory_excluding_stage(
        &self,
        manager: &OperationCoordinator,
        tx: Option<&str>,
    ) -> Result<Inventory, WorkbenchError> {
        let ignored = tx.map(|id| format!(".cca.{id}.tmp"));
        let mut files = Vec::new();
        for (&home, root) in &self.homes {
            let mut names = Vec::new();
            match home {
                Home::Codex => {
                    names.extend(["config.toml".to_string(), "auth.json".to_string()]);
                    for prefix in ["", "sqlite/"] {
                        let dir = tx_engine::checked_path(&root.join(prefix))?;
                        if !dir.try_exists()? {
                            continue;
                        }
                        for entry in fs::read_dir(dir)? {
                            let leaf = entry?.file_name();
                            let Some(name) = leaf.to_str() else { continue };
                            let Some(name) = sqlite_name(&root.join(prefix), name)? else {
                                continue;
                            };
                            if let Some(main) = name
                                .strip_suffix("-journal")
                                .filter(|main| is_database(main))
                            {
                                require_cold_database(&root.join(format!("{prefix}{main}")))?;
                            } else {
                                names.push(format!("{prefix}{name}"));
                            }
                        }
                    }
                }
                Home::Antigravity => names.push("config.json".into()),
                _ => {
                    names.push("claude_desktop_config.json".into());
                    collect_library(root, "configLibrary", &mut names, 0)?;
                }
            }
            names.sort();
            for name in names {
                if ignored
                    .as_ref()
                    .is_some_and(|suffix| name.ends_with(suffix))
                {
                    continue;
                }
                let path = self.target(home, &name)?;
                if let Some(meta) = checked_file(&path)? {
                    if files.len() >= MAX_FILES {
                        return Err(invalid());
                    }
                    let digest = tx_engine::file_sha256_hex(&path)?;
                    let selector = selector(&path, &name, &meta, &digest)?;
                    files.push(Member {
                        home,
                        name,
                        size: meta.len(),
                        digest,
                        selector,
                    });
                }
            }
        }
        let inventory = Inventory {
            bindings: self.bindings()?,
            generation: self.generation(manager)?,
            files,
        };
        inventory.validate()?;
        Ok(inventory)
    }
}

fn collect_library(
    root: &Path,
    relative: &str,
    names: &mut Vec<String>,
    depth: usize,
) -> Result<(), WorkbenchError> {
    if depth > 16 {
        return Err(unsafe_path());
    }
    let dir = tx_engine::checked_path(&root.join(relative))?;
    if !dir.try_exists()? {
        return Ok(());
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let leaf = entry.file_name().into_string().map_err(|_| unsafe_path())?;
        let name = format!("{relative}/{leaf}");
        if !valid_member(Home::Desktop, &name) || names.len() > MAX_FILES {
            return Err(unsafe_path());
        }
        let path = tx_engine::checked_path(&entry.path())?;
        if path.is_dir() {
            collect_library(root, &name, names, depth + 1)?;
        } else {
            names.push(name);
        }
    }
    Ok(())
}
