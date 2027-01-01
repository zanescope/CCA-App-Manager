//! Reversible Windows Desktop & Start Menu `.lnk` shortcut manager and Codex portable
//! `LaunchCodex.exe` materializer.
//!
//! Conservative safety guarantees:
//! - Uses native Win32 COM (`IShellLinkW` + `IPersistFile`) with zero PowerShell / script spawns.
//! - Resolves real user Desktop via `SHGetKnownFolderPath` (`directories::UserDirs::desktop_dir`),
//!   handling OneDrive Known Folder Move cleanly.
//! - Rejects symlinks and NTFS reparse points before reading, writing, or deleting any `.lnk`.
//! - Before overwriting any pre-existing `.lnk` file that CCA did not create, backs up its exact
//!   raw bytes to `<shared_state>/shortcut-backups/<app>/<slot>.lnk.bak` so switching back or
//!   uninstalling a portable copy restores the user's original shortcut byte-for-byte.
//! - Never deletes a CCA-created shortcut if the user later replaced it with an unrelated target.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::fs;
use std::path::{Path, PathBuf};

use fs_guard::is_symlink_or_reparse;
#[cfg(windows)]
use serde::{Deserialize, Serialize};
#[cfg(windows)]
use tx_engine::{create_synced_directories, write_atomic_json};
use tx_engine::{file_sha256_hex, sha256_hex, SharedStateRoot};

#[cfg(windows)]
use crate::claude_protocol::{
    normalize_exe_compare_key, path_is_inside_root, strip_extended_prefix,
};
use crate::{ErrorCode, WorkbenchError};

pub const CODEX_LAUNCHER_EXE_NAME: &str = "LaunchCodex.exe";

#[derive(Debug, Clone)]
pub struct ShortcutDirs {
    pub desktop_dir: Option<PathBuf>,
    pub start_menu_programs: Option<PathBuf>,
    pub user_home: Option<PathBuf>,
}

impl ShortcutDirs {
    pub fn from_system() -> Self {
        let user_dirs = directories::UserDirs::new();
        let base_dirs = directories::BaseDirs::new();
        let user_home = user_dirs.as_ref().map(|u| u.home_dir().to_path_buf());
        let desktop_dir = user_dirs
            .as_ref()
            .and_then(|u| u.desktop_dir().map(Path::to_path_buf))
            .or_else(|| user_home.as_ref().map(|h| h.join("Desktop")));

        #[cfg(windows)]
        let roaming = std::env::var_os("APPDATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| base_dirs.as_ref().map(|b| b.data_dir().to_path_buf()));
        #[cfg(not(windows))]
        let roaming = base_dirs.as_ref().map(|b| b.data_dir().to_path_buf());

        let start_menu_programs = roaming.map(|r| {
            r.join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs")
        });

        Self {
            desktop_dir,
            start_menu_programs,
            user_home,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ShortcutSyncSpec {
    pub app: String,
    pub install_root: PathBuf,
    pub launch_exe: PathBuf,
    pub icon_exe: PathBuf,
    pub description: String,
    pub is_portable_copy: bool,
}

#[cfg(windows)]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManagedShortcutSlot {
    slot_id: String,
    lnk_path: PathBuf,
    created_by_cca: bool,
    backup_filename: Option<String>,
    managed_lnk_sha256: String,
    managed_target_path: String,
}

#[cfg(windows)]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShortcutManagedState {
    schema_version: u8,
    app: String,
    managed_install_root: String,
    slots: Vec<ManagedShortcutSlot>,
    updated_at: String,
}

#[cfg(windows)]
fn state_dir_for_app(shared: &SharedStateRoot, app: &str) -> PathBuf {
    shared.base_dir().join("shortcut-backups").join(app)
}

#[cfg(windows)]
fn state_file_for_app(shared: &SharedStateRoot, app: &str) -> PathBuf {
    state_dir_for_app(shared, app).join("state.json")
}

#[cfg(windows)]
fn load_state(
    shared: &SharedStateRoot,
    app: &str,
) -> Result<Option<ShortcutManagedState>, WorkbenchError> {
    let path = state_file_for_app(shared, app);
    let previous = read_state_file(&path, app)?;
    let pending = path.with_file_name("pending.json");
    if let Some(staged) = read_state_file(&pending, app)? {
        // The last slot is the one being published. A crash can leave the
        // journal on either side of the .lnk rename. Never replay a write
        // over the user's file or infer publication from just its target.
        let slot = staged
            .slots
            .last()
            .ok_or_else(|| WorkbenchError::precondition("快捷方式待恢复记录为空。"))?;
        ensure_safe_shortcut_path(&slot.lnk_path)?;
        if !slot.lnk_path.parent().is_some_and(Path::is_dir) {
            return Err(WorkbenchError::precondition(
                "快捷方式目录暂不可用，请恢复后重试。",
            ));
        }
        if slot.lnk_path.try_exists()?
            && file_sha256_hex(&slot.lnk_path)? == slot.managed_lnk_sha256
        {
            fs::rename(&pending, &path)?;
            return Ok(Some(staged));
        }
        fs::remove_file(&pending)?;
    }
    Ok(previous)
}

#[cfg(windows)]
fn read_state_file(path: &Path, app: &str) -> Result<Option<ShortcutManagedState>, WorkbenchError> {
    ensure_safe_shortcut_path(path)?;
    let raw = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let invalid = || WorkbenchError::precondition("快捷方式记录异常，已保留现有文件和备份。");
    let state: ShortcutManagedState = serde_json::from_slice(&raw).map_err(|_| invalid())?;
    if state.schema_version != 1
        || state.app != app
        || state.slots.iter().any(|slot| {
            slot.managed_target_path.is_empty()
                || !slot.lnk_path.is_absolute()
                || slot.created_by_cca == slot.backup_filename.is_some()
                || slot
                    .lnk_path
                    .extension()
                    .is_none_or(|ext| !ext.eq_ignore_ascii_case("lnk"))
                || slot.backup_filename.as_ref().is_some_and(|name| {
                    !name.ends_with(".lnk.bak") || name.contains(['/', '\\', ':'])
                })
        })
    {
        return Err(invalid());
    }
    Ok(Some(state))
}

// The COM queue protects individual shell calls. Serialize the full
// read/backup/replace/record sequence across copies as well.
#[cfg(windows)]
fn lock_slots(dir: &Path) -> Result<fs::File, WorkbenchError> {
    let path = dir.join("slots.lock");
    ensure_safe_shortcut_path(&path)?;
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?;
    file.try_lock().map_err(|e| match e {
        fs::TryLockError::WouldBlock => WorkbenchError::new(
            ErrorCode::OperationBusy,
            "另一副本正在更新快捷方式，请稍后重试。",
        ),
        fs::TryLockError::Error(e) => e.into(),
    })?;
    Ok(file)
}

#[cfg(windows)]
fn still_managed(slot: &ManagedShortcutSlot) -> Result<bool, WorkbenchError> {
    if !slot.lnk_path.try_exists()? {
        return Ok(true);
    }
    if file_sha256_hex(&slot.lnk_path)?.eq_ignore_ascii_case(&slot.managed_lnk_sha256) {
        return Ok(true);
    }
    Ok(
        win_lnk::read_lnk_target(&slot.lnk_path).is_some_and(|target| {
            normalize_exe_compare_key(&target)
                == normalize_exe_compare_key(&slot.managed_target_path)
        }),
    )
}

fn ensure_safe_shortcut_path(path: &Path) -> Result<(), WorkbenchError> {
    if let Some(parent) = path.parent() {
        if parent.exists() && is_symlink_or_reparse(parent).unwrap_or(true) {
            return Err(WorkbenchError::new(
                ErrorCode::UnsafePath,
                format!(
                    "快捷方式父目录为符号链接或重解析点，已拒绝操作：{}",
                    parent.display()
                ),
            ));
        }
    }
    if path.exists() && is_symlink_or_reparse(path).unwrap_or(true) {
        return Err(WorkbenchError::new(
            ErrorCode::UnsafePath,
            format!(
                "快捷方式文件为符号链接或重解析点，已拒绝操作：{}",
                path.display()
            ),
        ));
    }
    Ok(())
}

/// Materialize `LaunchCodex.exe` + `cca-portable-launch.txt` inside a validated Codex portable
/// installation root so Desktop/Start Menu shortcuts and `codex://` protocol handlers work
/// independently even if the workbench executable is later moved or deleted.
pub fn ensure_codex_portable_launcher(
    portable_root: &Path,
    embedded_launcher_bytes: &[u8],
) -> Result<(PathBuf, PathBuf), WorkbenchError> {
    if embedded_launcher_bytes.is_empty() {
        return Err(WorkbenchError::precondition(
            "缺少内置 LaunchCodex.exe 字节数据。",
        ));
    }
    let spec = adapter_codex::plan_codex_portable_launch_with_process_env(portable_root)
        .map_err(WorkbenchError::from)?;
    let rel_exe = spec
        .exe_path
        .strip_prefix(&spec.install_root)
        .map_err(|_| WorkbenchError::precondition("无法计算 Codex 便携副本主程序相对路径。"))?;
    let rel_str = rel_exe.to_string_lossy().replace('\\', "/");
    let config_text =
        adapter_codex::format_portable_launch_config(&rel_str, spec.requires_bundled_cli)
            .map_err(WorkbenchError::from)?;

    let cfg_path = spec
        .install_root
        .join(adapter_codex::PORTABLE_LAUNCH_CONFIG_NAME);
    ensure_safe_shortcut_path(&cfg_path)?;
    let needs_cfg_write = fs::read_to_string(&cfg_path)
        .map(|cur| cur != config_text)
        .unwrap_or(true);
    if needs_cfg_write {
        let tmp = spec.install_root.join(format!(
            "{}.{}.tmp",
            adapter_codex::PORTABLE_LAUNCH_CONFIG_NAME,
            uuid::Uuid::new_v4().simple()
        ));
        fs::write(&tmp, config_text.as_bytes())?;
        if let Err(err) = fs::rename(&tmp, &cfg_path) {
            let _ = fs::remove_file(&tmp);
            return Err(err.into());
        }
    }

    let launcher_path = spec.install_root.join(CODEX_LAUNCHER_EXE_NAME);
    ensure_safe_shortcut_path(&launcher_path)?;
    let expected_sha = sha256_hex(embedded_launcher_bytes);
    let needs_bin_write = !launcher_path.is_file()
        || file_sha256_hex(&launcher_path)
            .map(|actual| !actual.eq_ignore_ascii_case(&expected_sha))
            .unwrap_or(true);
    if needs_bin_write {
        let tmp = spec.install_root.join(format!(
            "{}.{}.tmp",
            CODEX_LAUNCHER_EXE_NAME,
            uuid::Uuid::new_v4().simple()
        ));
        fs::write(&tmp, embedded_launcher_bytes)?;
        if let Err(err) = fs::rename(&tmp, &launcher_path) {
            let _ = fs::remove_file(&tmp);
            return Err(err.into());
        }
    }

    Ok((launcher_path, spec.exe_path))
}

#[cfg(windows)]
fn desktop_shortcut_name(app: &str) -> Option<&'static str> {
    match app {
        "claude" => Some("Claude.lnk"),
        "codex" => Some("Codex.lnk"),
        _ => None,
    }
}

#[cfg(windows)]
fn start_menu_portable_shortcut_name(app: &str) -> Option<&'static str> {
    match app {
        "claude" => Some("Claude（便携副本）.lnk"),
        "codex" => Some("Codex（便携副本）.lnk"),
        _ => None,
    }
}

#[cfg(windows)]
fn existing_official_start_menu_candidates(app: &str, programs_dir: &Path) -> Vec<PathBuf> {
    match app {
        "claude" => vec![
            programs_dir.join("Anthropic").join("Claude.lnk"),
            programs_dir.join("Claude.lnk"),
        ],
        "codex" => vec![programs_dir.join("Codex.lnk")],
        _ => Vec::new(),
    }
}

/// Synchronize Desktop & Start Menu `.lnk` shortcuts for `spec.app` so clicking them always
/// launches the active portable copy (backing up any pre-existing official `.lnk` byte-for-byte).
pub fn sync_shortcuts_in_dirs(
    shared: &SharedStateRoot,
    dirs: &ShortcutDirs,
    spec: &ShortcutSyncSpec,
) -> Result<(), WorkbenchError> {
    #[cfg(not(windows))]
    {
        let _ = (shared, dirs, spec);
        Ok(())
    }
    #[cfg(windows)]
    {
        let app = spec.app.as_str();
        let Some(desktop_name) = desktop_shortcut_name(app) else {
            return Ok(());
        };
        let state_dir = state_dir_for_app(shared, app);
        create_synced_directories(&state_dir)?;

        let _lock = lock_slots(&state_dir)?;
        let prev_state = load_state(shared, app)?;

        let working_dir = dirs
            .user_home
            .as_deref()
            .filter(|p| p.is_dir())
            .unwrap_or(&spec.install_root);
        let target_clean = strip_extended_prefix(&spec.launch_exe);
        let icon_clean = strip_extended_prefix(&spec.icon_exe);
        let work_clean = strip_extended_prefix(working_dir);
        let target_str = target_clean.display().to_string();

        let mut next_slots = prev_state.map(|s| s.slots).unwrap_or_default();
        let mut upsert_slot = |slot_id: &str, lnk_path: PathBuf| -> Result<(), WorkbenchError> {
            ensure_safe_shortcut_path(&lnk_path)?;
            if let Some(parent) = lnk_path.parent() {
                if !parent.is_dir() {
                    create_synced_directories(parent)?;
                }
            }
            let existing_slot = next_slots.iter().find(|s| {
                normalize_exe_compare_key(&s.lnk_path.to_string_lossy())
                    == normalize_exe_compare_key(&lnk_path.to_string_lossy())
            });
            let existing_slot = existing_slot.cloned();
            let existing_slot = existing_slot.as_ref();
            if let Some(slot) = existing_slot {
                if !still_managed(slot)? {
                    return Ok(());
                }
            }
            let slot_id = if let Some(slot) = existing_slot {
                slot.slot_id.clone()
            } else if next_slots.iter().any(|slot| slot.slot_id == slot_id) {
                format!("{slot_id}-{}", uuid::Uuid::new_v4().simple())
            } else {
                slot_id.to_string()
            };
            let (created_by_cca, backup_filename) = if let Some(prev) = existing_slot {
                (prev.created_by_cca, prev.backup_filename.clone())
            } else if lnk_path.is_file() {
                let mut bak_name = format!("{slot_id}.lnk.bak");
                if state_dir.join(&bak_name).try_exists()? {
                    bak_name = format!("{slot_id}-{}.lnk.bak", uuid::Uuid::new_v4().simple());
                }
                fs::copy(&lnk_path, state_dir.join(&bak_name))?;
                (false, Some(bak_name))
            } else {
                (true, None)
            };

            let tmp = lnk_path.with_file_name(format!(".cca-{}.lnk", uuid::Uuid::new_v4()));
            let save = || -> Result<(), WorkbenchError> {
                win_lnk::write_lnk(
                    &tmp,
                    &target_clean,
                    "",
                    &work_clean,
                    &icon_clean,
                    &spec.description,
                )?;
                let managed_lnk_sha256 = file_sha256_hex(&tmp)?;
                next_slots.retain(|s| s.slot_id != slot_id);
                next_slots.push(ManagedShortcutSlot {
                    slot_id,
                    lnk_path: lnk_path.clone(),
                    created_by_cca,
                    backup_filename: backup_filename.clone(),
                    managed_lnk_sha256,
                    managed_target_path: target_str.clone(),
                });
                let state = ShortcutManagedState {
                    schema_version: 1,
                    app: app.to_owned(),
                    managed_install_root: strip_extended_prefix(&spec.install_root)
                        .display()
                        .to_string(),
                    slots: next_slots.clone(),
                    updated_at: chrono::Utc::now().to_rfc3339(),
                };
                let pending = state_dir.join("pending.json");
                write_atomic_json(&pending, &state, "shortcut-state")?;
                ensure_safe_shortcut_path(&lnk_path)?;
                if let Some(prev) = existing_slot {
                    if !still_managed(prev)? {
                        return Err(WorkbenchError::precondition("快捷方式已更改，请重新检查。"));
                    }
                } else if created_by_cca {
                    if lnk_path.try_exists()? {
                        return Err(WorkbenchError::precondition("快捷方式已出现，请重新检查。"));
                    }
                } else if let Some(name) = &backup_filename {
                    if file_sha256_hex(&lnk_path)? != file_sha256_hex(&state_dir.join(name))? {
                        return Err(WorkbenchError::precondition("快捷方式备份后发生变化。"));
                    }
                }
                fs::rename(&tmp, &lnk_path)?;
                fs::rename(&pending, state_file_for_app(shared, app))?;
                Ok(())
            };
            if let Err(e) = save() {
                let _ = fs::remove_file(&tmp);
                return Err(e);
            }
            Ok(())
        };

        if let Some(ref desktop) = dirs.desktop_dir {
            if desktop.is_dir() {
                upsert_slot("desktop", desktop.join(desktop_name))?;
            }
        }
        if let Some(ref programs) = dirs.start_menu_programs {
            if programs.is_dir() {
                if spec.is_portable_copy {
                    if let Some(portable_sm_name) = start_menu_portable_shortcut_name(app) {
                        upsert_slot("start-menu-portable", programs.join(portable_sm_name))?;
                    }
                }
                for (idx, cand) in existing_official_start_menu_candidates(app, programs)
                    .into_iter()
                    .enumerate()
                {
                    if cand.is_file() {
                        upsert_slot(&format!("start-menu-official-{idx}"), cand)?;
                    }
                }
            }
        }

        Ok(())
    }
}

/// Restore backed-up original `.lnk` shortcuts and remove CCA-created portable shortcuts for `app`.
/// When `owned_root` is `Some(root)`, only restores slots that belong to `root` so uninstalling an
/// inactive portable copy never touches an active Official installation's shortcuts.
pub fn restore_shortcuts_in_dirs(
    shared: &SharedStateRoot,
    app: &str,
    owned_root: Option<&Path>,
) -> Result<(), WorkbenchError> {
    #[cfg(not(windows))]
    {
        let _ = (shared, app, owned_root);
        Ok(())
    }
    #[cfg(windows)]
    {
        if desktop_shortcut_name(app).is_none() || !state_dir_for_app(shared, app).try_exists()? {
            return Ok(());
        }
        let state_dir = state_dir_for_app(shared, app);
        let _lock = lock_slots(&state_dir)?;
        let Some(state) = load_state(shared, app)? else {
            return Ok(());
        };
        let mut remaining_slots = Vec::new();
        let mut completed = Vec::new();
        for slot in state.slots {
            if owned_root.is_some_and(|root| !path_is_inside_root(&slot.managed_target_path, root))
            {
                remaining_slots.push(slot);
                continue;
            }
            ensure_safe_shortcut_path(&slot.lnk_path)?;
            if !still_managed(&slot)? {
                // A previous restore may have stopped at a later slot before
                // committing the reduced state. Finish only exact restorations.
                if let Some(ref name) = slot.backup_filename {
                    let bak = state_dir.join(name);
                    ensure_safe_shortcut_path(&bak)?;
                    if bak.try_exists()?
                        && file_sha256_hex(&bak)? == file_sha256_hex(&slot.lnk_path)?
                    {
                        completed.push(bak);
                        continue;
                    }
                }
                // Keep the user's replacement, the original backup and its provenance.
                remaining_slots.push(slot);
                continue;
            }
            if let Some(ref name) = slot.backup_filename {
                let bak = state_dir.join(name);
                ensure_safe_shortcut_path(&bak)?;
                let tmp = slot
                    .lnk_path
                    .with_file_name(format!(".cca-restore-{}.lnk.tmp", uuid::Uuid::new_v4()));
                let result = (|| -> Result<(), WorkbenchError> {
                    fs::copy(&bak, &tmp)?;
                    if !still_managed(&slot)? {
                        return Err(WorkbenchError::precondition("还原前快捷方式已更改。"));
                    }
                    fs::rename(&tmp, &slot.lnk_path)?;
                    Ok(())
                })();
                if let Err(e) = result {
                    let _ = fs::remove_file(&tmp);
                    return Err(e);
                }
                completed.push(bak);
            } else if slot.created_by_cca && slot.lnk_path.try_exists()? {
                fs::remove_file(&slot.lnk_path)?;
            }
        }

        let state_file = state_file_for_app(shared, app);
        if remaining_slots.is_empty() {
            if state_file.is_file() {
                fs::remove_file(&state_file)?;
            }
        } else {
            let updated = ShortcutManagedState {
                slots: remaining_slots,
                updated_at: chrono::Utc::now().to_rfc3339(),
                ..state
            };
            write_atomic_json(&state_file, &updated, "shortcut-state")?;
        }
        for path in completed {
            fs::remove_file(path)?;
        }
        Ok(())
    }
}

#[cfg(windows)]
mod win_lnk {
    use super::*;
    use windows::Win32::Foundation::{MAX_PATH, RPC_E_CHANGED_MODE};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED, STGM,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    use windows_core::{Interface, HSTRING, PCWSTR};

    // ShellLink's in-process handlers must not race apartment teardown on
    // another worker. Serialize from before CoInitializeEx until *after*
    // the interfaces are released and CoUninitialize has returned.
    // One FIFO, including the current owner. A busy caller must not jump
    // ahead of an existing waiter by immediately taking the next COM turn.
    struct ShellLinkQueue {
        order: std::sync::Mutex<std::collections::VecDeque<std::thread::ThreadId>>,
        changed: std::sync::Condvar,
    }

    impl ShellLinkQueue {
        const fn new() -> Self {
            Self {
                order: std::sync::Mutex::new(std::collections::VecDeque::new()),
                changed: std::sync::Condvar::new(),
            }
        }

        fn enter(&self, limit: std::time::Duration) -> Option<ShellLinkTurn<'_>> {
            let id = std::thread::current().id();
            let mut order = self.order.lock().unwrap_or_else(|e| e.into_inner());
            if order.contains(&id) {
                return None;
            }
            order.push_back(id);
            let (mut order, _) = self
                .changed
                .wait_timeout_while(order, limit, |queue| queue.front() != Some(&id))
                .unwrap_or_else(|e| e.into_inner());
            if order.front() != Some(&id) {
                order.retain(|w| *w != id);
                return None;
            }
            Some(ShellLinkTurn(self, std::marker::PhantomData))
        }
    }

    // Like MutexGuard, this token cannot move to another apartment.
    struct ShellLinkTurn<'a>(
        &'a ShellLinkQueue,
        std::marker::PhantomData<std::rc::Rc<()>>,
    );

    impl Drop for ShellLinkTurn<'_> {
        fn drop(&mut self) {
            let mut order = self.0.order.lock().unwrap_or_else(|e| e.into_inner());
            debug_assert_eq!(order.front(), Some(&std::thread::current().id()));
            order.pop_front();
            self.0.changed.notify_all();
        }
    }

    static SHELL_LINK: ShellLinkQueue = ShellLinkQueue::new();

    #[test]
    fn shell_link_queue_preserves_order_and_removes_timed_out_waiters() {
        use std::time::{Duration, Instant};
        let queue = ShellLinkQueue::new();
        let hold = queue.enter(Duration::ZERO).unwrap();
        assert!(queue.enter(Duration::ZERO).is_none());
        let completed = std::sync::Mutex::new(Vec::new());
        std::thread::scope(|scope| {
            let queue = &queue;
            let completed = &completed;
            for n in 0..3 {
                scope.spawn(move || {
                    let _turn = queue.enter(Duration::from_secs(10)).unwrap();
                    completed.lock().unwrap().push(n);
                });
                let start = Instant::now();
                while queue.order.lock().unwrap().len() != n + 2 {
                    assert!(start.elapsed() < Duration::from_secs(10));
                    std::thread::yield_now();
                }
            }
            scope
                .spawn(move || assert!(queue.enter(Duration::ZERO).is_none()))
                .join()
                .unwrap();
            assert_eq!(queue.order.lock().unwrap().len(), 4);
            drop(hold);
        });
        assert_eq!(*completed.lock().unwrap(), [0, 1, 2]);
        assert!(queue.enter(Duration::ZERO).is_some());
    }

    struct ComGuard {
        initialized: bool,
        _serial: ShellLinkTurn<'static>,
    }
    impl ComGuard {
        fn init() -> Result<Self, WorkbenchError> {
            let serial = SHELL_LINK
                .enter(std::time::Duration::from_secs(10))
                .ok_or_else(|| {
                    WorkbenchError::new(
                        crate::ErrorCode::OperationBusy,
                        "Windows 正在处理快捷方式，请稍后重试。",
                    )
                })?;
            // SAFETY: Standard per-thread STA COM initialization for IShellLinkW.
            let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            if hr.is_ok() {
                Ok(Self {
                    initialized: true,
                    _serial: serial,
                })
            } else if hr == RPC_E_CHANGED_MODE {
                // Thread already initialized COM in MTA; IShellLinkW still works, do not uninit.
                Ok(Self {
                    initialized: false,
                    _serial: serial,
                })
            } else {
                Err(WorkbenchError::unknown(format!(
                    "初始化 Windows COM 快捷方式接口失败：{hr:?}"
                )))
            }
        }
    }
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.initialized {
                // SAFETY: Matches successful CoInitializeEx on this thread.
                unsafe { CoUninitialize() };
            }
        }
    }

    pub(super) fn write_lnk(
        lnk_path: &Path,
        target_exe: &Path,
        arguments: &str,
        working_dir: &Path,
        icon_exe: &Path,
        description: &str,
    ) -> Result<(), WorkbenchError> {
        let _com = ComGuard::init()?;
        // SAFETY: Creating standard ShellLink COM object in-process.
        let link: IShellLinkW = unsafe {
            CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| WorkbenchError::unknown(format!("创建 ShellLink 失败：{e}")))?
        };
        let target_h = HSTRING::from(target_exe);
        let args_h = HSTRING::from(arguments);
        let work_h = HSTRING::from(working_dir);
        let icon_h = HSTRING::from(icon_exe);
        let desc_h = HSTRING::from(description);
        let lnk_h = HSTRING::from(lnk_path);

        // SAFETY: Valid HSTRING pointers live across each COM call.
        unsafe {
            link.SetPath(PCWSTR(target_h.as_ptr()))
                .map_err(|e| WorkbenchError::unknown(format!("设置快捷方式目标失败：{e}")))?;
            link.SetArguments(PCWSTR(args_h.as_ptr()))
                .map_err(|e| WorkbenchError::unknown(format!("设置快捷方式参数失败：{e}")))?;
            link.SetWorkingDirectory(PCWSTR(work_h.as_ptr()))
                .map_err(|e| WorkbenchError::unknown(format!("设置快捷方式工作目录失败：{e}")))?;
            link.SetIconLocation(PCWSTR(icon_h.as_ptr()), 0)
                .map_err(|e| WorkbenchError::unknown(format!("设置快捷方式图标失败：{e}")))?;
            link.SetDescription(PCWSTR(desc_h.as_ptr()))
                .map_err(|e| WorkbenchError::unknown(format!("设置快捷方式描述失败：{e}")))?;
            let persist: IPersistFile = link
                .cast()
                .map_err(|e| WorkbenchError::unknown(format!("获取 IPersistFile 失败：{e}")))?;
            persist
                .Save(PCWSTR(lnk_h.as_ptr()), true)
                .map_err(|e| WorkbenchError::unknown(format!("保存快捷方式失败：{e}")))?;
        }
        Ok(())
    }

    pub(super) fn read_lnk_target(lnk_path: &Path) -> Option<String> {
        let _com = ComGuard::init().ok()?;
        // SAFETY: Read-only load of an existing `.lnk` via IPersistFile + IShellLinkW::GetPath.
        let link: IShellLinkW =
            unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()? };
        let persist: IPersistFile = link.cast().ok()?;
        let lnk_h = HSTRING::from(lnk_path);
        unsafe {
            persist.Load(PCWSTR(lnk_h.as_ptr()), STGM(0)).ok()?;
            let mut buf = [0u16; MAX_PATH as usize];
            link.GetPath(&mut buf, std::ptr::null_mut(), 0).ok()?;
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            let s = String::from_utf16_lossy(&buf[..end]).trim().to_string();
            (!s.is_empty()).then_some(s)
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn concurrent_shell_link_roundtrips_keep_separate_targets() {
        let base = tempfile::tempdir().unwrap();
        let barrier = std::sync::Barrier::new(4);
        std::thread::scope(|scope| {
            for index in 0..4 {
                let dir = base.path().join(format!("shortcut-{index}"));
                fs::create_dir(&dir).unwrap();
                let exe = dir.join("Client.exe");
                fs::write(&exe, b"fixture").unwrap();
                let barrier = &barrier;
                scope.spawn(move || {
                    let shortcut = dir.join("Client.lnk");
                    barrier.wait();
                    for _ in 0..6 {
                        win_lnk::write_lnk(&shortcut, &exe, "", &dir, &exe, "Fixture").unwrap();
                        let target = win_lnk::read_lnk_target(&shortcut).unwrap();
                        assert_eq!(
                            fs::canonicalize(target).unwrap(),
                            exe.canonicalize().unwrap()
                        );
                    }
                });
            }
        });
    }

    #[test]
    fn shortcuts_backup_preexisting_retarget_and_restore_byte_for_byte() {
        let tmp = tempfile::tempdir().unwrap();
        let state = SharedStateRoot::with_base_dir(tmp.path().join("state"));
        let desktop = tmp.path().join("Desktop");
        let programs = tmp.path().join("Programs");
        let anthropic_sm = programs.join("Anthropic");
        let portable_root = tmp.path().join("claude-portable");
        let portable_app = portable_root.join("app");
        let official_root = tmp.path().join("AnthropicClaude");
        fs::create_dir_all(&desktop).unwrap();
        fs::create_dir_all(&anthropic_sm).unwrap();
        fs::create_dir_all(&portable_app).unwrap();
        fs::create_dir_all(&official_root).unwrap();

        let official_exe = official_root.join("claude.exe");
        let portable_exe = portable_app.join("Claude.exe");
        fs::write(&official_exe, b"MZ-OFFICIAL").unwrap();
        fs::write(&portable_exe, b"MZ-PORTABLE").unwrap();

        // Seed pre-existing official shortcuts on Desktop & Start Menu\Anthropic
        let desktop_lnk = desktop.join("Claude.lnk");
        let sm_official_lnk = anthropic_sm.join("Claude.lnk");
        win_lnk::write_lnk(
            &desktop_lnk,
            &official_exe,
            "--processStart Claude.exe",
            &official_root,
            &official_exe,
            "Official Claude",
        )
        .unwrap();
        win_lnk::write_lnk(
            &sm_official_lnk,
            &official_exe,
            "",
            &official_root,
            &official_exe,
            "Official Claude SM",
        )
        .unwrap();
        let orig_desktop_bytes = fs::read(&desktop_lnk).unwrap();
        let orig_sm_bytes = fs::read(&sm_official_lnk).unwrap();

        let dirs = ShortcutDirs {
            desktop_dir: Some(desktop.clone()),
            start_menu_programs: Some(programs.clone()),
            user_home: Some(tmp.path().to_path_buf()),
        };

        // 1. Sync to portable copy: backs up originals, updates Desktop + official SM, creates Start Menu portable shortcut
        sync_shortcuts_in_dirs(
            &state,
            &dirs,
            &ShortcutSyncSpec {
                app: "claude".into(),
                install_root: portable_root.clone(),
                launch_exe: portable_exe.clone(),
                icon_exe: portable_exe.clone(),
                description: "Claude Desktop（便携副本）".into(),
                is_portable_copy: true,
            },
        )
        .unwrap();

        let desktop_target = win_lnk::read_lnk_target(&desktop_lnk).unwrap();
        // The Windows shell expands 8.3 aliases when reading a shortcut.
        assert_eq!(
            fs::canonicalize(&desktop_target).unwrap(),
            fs::canonicalize(&portable_exe).unwrap()
        );
        let portable_sm_lnk = programs.join("Claude（便携副本）.lnk");
        assert!(portable_sm_lnk.is_file());

        // 2. Restore for an UNRELATED root does NOT touch our active portable shortcuts
        restore_shortcuts_in_dirs(&state, "claude", Some(&official_root)).unwrap();
        assert!(portable_sm_lnk.is_file());

        // 3. Restore for the owned portable root restores exact original bytes & deletes CCA-created portable SM shortcut
        restore_shortcuts_in_dirs(&state, "claude", Some(&portable_root)).unwrap();
        assert_eq!(fs::read(&desktop_lnk).unwrap(), orig_desktop_bytes);
        assert_eq!(fs::read(&sm_official_lnk).unwrap(), orig_sm_bytes);
        assert!(!portable_sm_lnk.exists());
    }

    #[test]
    fn restore_skips_cca_created_shortcut_if_user_replaced_with_unrelated_target() {
        let tmp = tempfile::tempdir().unwrap();
        let state = SharedStateRoot::with_base_dir(tmp.path().join("state"));
        let desktop = tmp.path().join("Desktop");
        let programs = tmp.path().join("Programs");
        let portable_root = tmp.path().join("codex-portable");
        let user_custom = tmp.path().join("user-custom-app");
        fs::create_dir_all(&desktop).unwrap();
        fs::create_dir_all(&programs).unwrap();
        fs::create_dir_all(&portable_root).unwrap();
        fs::create_dir_all(&user_custom).unwrap();

        let launcher = portable_root.join("LaunchCodex.exe");
        let custom_exe = user_custom.join("MyApp.exe");
        fs::write(&launcher, b"MZ-LAUNCHER").unwrap();
        fs::write(&custom_exe, b"MZ-CUSTOM").unwrap();

        let dirs = ShortcutDirs {
            desktop_dir: Some(desktop.clone()),
            start_menu_programs: Some(programs.clone()),
            user_home: Some(tmp.path().to_path_buf()),
        };

        sync_shortcuts_in_dirs(
            &state,
            &dirs,
            &ShortcutSyncSpec {
                app: "codex".into(),
                install_root: portable_root.clone(),
                launch_exe: launcher,
                icon_exe: custom_exe.clone(),
                description: "Codex Desktop（便携副本）".into(),
                is_portable_copy: true,
            },
        )
        .unwrap();

        let desktop_lnk = desktop.join("Codex.lnk");
        assert!(desktop_lnk.is_file());

        // User overwrites Desktop\Codex.lnk with an unrelated program
        win_lnk::write_lnk(
            &desktop_lnk,
            &custom_exe,
            "",
            &user_custom,
            &custom_exe,
            "Mine",
        )
        .unwrap();

        restore_shortcuts_in_dirs(&state, "codex", Some(&portable_root)).unwrap();
        assert!(
            desktop_lnk.is_file(),
            "must NOT delete a desktop shortcut the user manually replaced"
        );
        assert!(!programs.join("Codex（便携副本）.lnk").exists());
    }

    fn fixture_spec(root: &Path) -> ShortcutSyncSpec {
        fs::create_dir_all(root).unwrap();
        let exe = root.join("Claude.exe");
        fs::write(&exe, b"fixture").unwrap();
        ShortcutSyncSpec {
            app: "claude".into(),
            install_root: root.to_path_buf(),
            launch_exe: exe.clone(),
            icon_exe: exe,
            description: "test".into(),
            is_portable_copy: true,
        }
    }

    #[test]
    fn inactive_copy_retains_unavailable_desktop_and_restore_is_retryable() {
        let tmp = tempfile::tempdir().unwrap();
        let shared = SharedStateRoot::with_base_dir(tmp.path().join("state"));
        let first = fixture_spec(&tmp.path().join("first"));
        let second = fixture_spec(&tmp.path().join("second"));
        let desktop = tmp.path().join("desktop");
        fs::create_dir(&desktop).unwrap();
        let link = desktop.join("Claude.lnk");
        fs::write(&link, b"original").unwrap();
        let mut dirs = ShortcutDirs {
            desktop_dir: Some(desktop.clone()),
            start_menu_programs: None,
            user_home: None,
        };
        sync_shortcuts_in_dirs(&shared, &dirs, &first).unwrap();
        let managed = fs::read(&link).unwrap();
        dirs.desktop_dir = None;
        sync_shortcuts_in_dirs(&shared, &dirs, &second).unwrap();
        restore_shortcuts_in_dirs(&shared, "claude", Some(&second.install_root)).unwrap();
        assert_eq!(fs::read(&link).unwrap(), managed);
        let moved = tmp.path().join("offline");
        fs::rename(&desktop, &moved).unwrap();
        assert!(restore_shortcuts_in_dirs(&shared, "claude", Some(&first.install_root)).is_err());
        assert!(load_state(&shared, "claude").unwrap().is_some());
        fs::rename(moved, desktop).unwrap();
        restore_shortcuts_in_dirs(&shared, "claude", Some(&first.install_root)).unwrap();
        assert_eq!(fs::read(link).unwrap(), b"original");
    }

    #[test]
    fn user_replacement_survives_sync_and_restore_even_with_a_backup() {
        let tmp = tempfile::tempdir().unwrap();
        let shared = SharedStateRoot::with_base_dir(tmp.path().join("state"));
        let spec = fixture_spec(&tmp.path().join("app"));
        let dirs = ShortcutDirs {
            desktop_dir: Some(tmp.path().to_path_buf()),
            start_menu_programs: None,
            user_home: None,
        };
        let link = tmp.path().join("Claude.lnk");
        fs::write(&link, b"original").unwrap();
        sync_shortcuts_in_dirs(&shared, &dirs, &spec).unwrap();
        fs::write(&link, b"user replacement").unwrap();
        sync_shortcuts_in_dirs(&shared, &dirs, &spec).unwrap();
        assert_eq!(fs::read(&link).unwrap(), b"user replacement");
        restore_shortcuts_in_dirs(&shared, "claude", None).unwrap();
        assert_eq!(fs::read(link).unwrap(), b"user replacement");
        assert_eq!(
            fs::read(state_dir_for_app(&shared, "claude").join("desktop.lnk.bak")).unwrap(),
            b"original"
        );
    }

    #[test]
    fn competing_slot_operations_and_bad_records_preserve_the_original() {
        let tmp = tempfile::tempdir().unwrap();
        let shared = SharedStateRoot::with_base_dir(tmp.path().join("state"));
        let spec = fixture_spec(&tmp.path().join("app"));
        let dirs = ShortcutDirs {
            desktop_dir: Some(tmp.path().to_path_buf()),
            start_menu_programs: None,
            user_home: None,
        };
        let link = tmp.path().join("Claude.lnk");
        fs::write(&link, b"original").unwrap();
        let dir = state_dir_for_app(&shared, "claude");
        fs::create_dir_all(&dir).unwrap();
        let lock = lock_slots(&dir).unwrap();
        assert!(sync_shortcuts_in_dirs(&shared, &dirs, &spec).is_err());
        assert!(restore_shortcuts_in_dirs(&shared, "claude", None).is_err());
        assert_eq!(fs::read(&link).unwrap(), b"original");
        drop(lock);
        sync_shortcuts_in_dirs(&shared, &dirs, &spec).unwrap();
        let state = dir.join("state.json");
        let record = fs::read(&state).unwrap();
        let managed = fs::read(&link).unwrap();
        fs::write(&state, b"{").unwrap();
        assert!(sync_shortcuts_in_dirs(&shared, &dirs, &spec).is_err());
        assert!(restore_shortcuts_in_dirs(&shared, "claude", None).is_err());
        assert_eq!(fs::read(&link).unwrap(), managed);
        fs::write(&state, record).unwrap();
        fs::write(&link, b"original").unwrap();
        restore_shortcuts_in_dirs(&shared, "claude", None).unwrap();
        assert!(!state.exists());
        assert!(!dir.join("desktop.lnk.bak").exists());
        assert_eq!(fs::read(link).unwrap(), b"original");
    }

    #[test]
    fn interrupted_publication_recovers_only_the_installed_bytes() {
        for published in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let shared = SharedStateRoot::with_base_dir(tmp.path().join("state"));
            let spec = fixture_spec(&tmp.path().join("app"));
            let dirs = ShortcutDirs {
                desktop_dir: Some(tmp.path().to_path_buf()),
                start_menu_programs: None,
                user_home: None,
            };
            let link = tmp.path().join("Claude.lnk");
            fs::write(&link, b"original").unwrap();
            sync_shortcuts_in_dirs(&shared, &dirs, &spec).unwrap();
            let state = state_file_for_app(&shared, "claude");
            let pending = state.with_file_name("pending.json");
            fs::rename(&state, &pending).unwrap();
            if !published {
                fs::write(&link, b"unrelated").unwrap();
            }
            restore_shortcuts_in_dirs(&shared, "claude", Some(&spec.install_root)).unwrap();
            assert_eq!(
                fs::read(&link).unwrap(),
                if published {
                    &b"original"[..]
                } else {
                    &b"unrelated"[..]
                }
            );
            assert!(!state.exists() && !pending.exists());
        }
    }
}
