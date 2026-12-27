//! Recovery authority is narrower than installation authority. A reviewed
//! journal may query its original product, never start a program.
use super::*;
use installer::{NativeExecOutcome, NativeInstallerDriver};
use std::cell::OnceCell;

pub(super) type Observation = fn(&str) -> Result<Option<(String, PathBuf)>, WorkbenchError>;

fn uncertain() -> WorkbenchError {
    WorkbenchError::precondition("无法核实原生应用的本体和系统登记，请保留清理项目并重新扫描。")
}

pub(super) fn require_pending(
    shared: &SharedStateRoot,
    record: &ManagedInstallRecord,
) -> Result<(), WorkbenchError> {
    let app = &record.app_id;
    if !matches!(app.as_str(), "codex" | "claude" | "antigravity")
        || record.install_id != format!("{app}-native")
        || record.kind != CatalogAppKind::Desktop
        || record.system_product_id.as_ref() != Some(app)
        || record.binary_path.is_some()
        || !record.owned_shortcuts.is_empty()
        || !record.owned_path_entries.is_empty()
        || record.install_root != shared.base_dir().join("native-products").join(app)
    {
        return Err(uncertain());
    }
    tx_engine::checked_path(&record.install_root)?;
    if !installer::inspect_pending_uninstall_plan(shared, &record.install_root)?
        .is_some_and(|(plan, _)| plan.install_id == record.install_id)
    {
        return Err(WorkbenchError::precondition(
            "系统安装版请在“卸载与清理”中选择对应的安装目录，再核对官方卸载结果。",
        ));
    }
    Ok(())
}

pub(super) struct Observer<'a> {
    app: &'a str,
    observe: Observation,
    verified_root: OnceCell<String>,
}

impl<'a> Observer<'a> {
    pub(super) fn new(app: &'a str, observe: Observation) -> Self {
        Self {
            app,
            observe,
            verified_root: OnceCell::new(),
        }
    }
}

impl NativeInstallerDriver for Observer<'_> {
    fn target_root_id(&self) -> Option<&str> {
        self.verified_root.get().map(String::as_str)
    }

    fn query_installed_version(&self, id: &str) -> installer::Result<Option<String>> {
        if id != self.app {
            return Err(InstallerError::Hook(Box::new(uncertain())));
        }
        let Some((version, root)) =
            (self.observe)(id).map_err(|err| InstallerError::Hook(Box::new(err)))?
        else {
            return Ok(None);
        };
        if !root.is_dir() || version.is_empty() {
            return Err(InstallerError::Hook(Box::new(uncertain())));
        }
        let (_, physical) = tx_engine::canonical_install_root_id(&root)?;
        if self.verified_root.get_or_init(|| physical.clone()) != &physical {
            return Err(InstallerError::Hook(Box::new(uncertain())));
        }
        Ok(Some(version))
    }

    fn run_installer(&self, _: &Path, _: &str, _: &str) -> installer::Result<NativeExecOutcome> {
        Err(InstallerError::PreconditionFailed(
            "恢复卸载不能启动安装器。".into(),
        ))
    }
    fn run_uninstaller(&self, _: &str) -> installer::Result<NativeExecOutcome> {
        Err(InstallerError::PreconditionFailed(
            "恢复卸载不能再次启动系统向导。".into(),
        ))
    }
}

#[cfg(target_os = "macos")]
pub(super) fn observe(app: &str) -> Result<Option<(String, PathBuf)>, WorkbenchError> {
    if crate::scan::macos::all_absent(app)? {
        return Ok(None);
    }
    match crate::scan::macos::discover(app)? {
        (Some(version), Some(root)) => Ok(Some((version, root))),
        _ => Err(uncertain()),
    }
}

#[cfg(any(windows, target_os = "linux", test))]
fn verify_payload(
    registered: bool,
    candidates: &[PathBuf],
    exe: &str,
) -> Result<Option<(String, PathBuf)>, WorkbenchError> {
    let mut found = None;
    for candidate in candidates {
        let root = tx_engine::checked_path(candidate)?;
        let binary = tx_engine::checked_path(&root.join(exe))?;
        let archive = tx_engine::checked_path(&root.join("resources/app.asar"))?;
        if !binary.try_exists()? && !archive.try_exists()? {
            continue;
        }
        if !registered || !binary.is_file() || !archive.is_file() {
            return Err(uncertain());
        }
        let version = asar_core::open_header(&archive)
            .ok()
            .and_then(|p| p.extract_package_version())
            .ok_or_else(uncertain)?;
        if let Some(previous) = &found {
            if previous != &(version, root) {
                return Err(uncertain());
            }
        } else {
            found = Some((version, root));
        }
    }
    if registered && found.is_none() {
        return Err(uncertain());
    }
    Ok(found)
}

#[cfg(windows)]
fn registered(keys: &[&str]) -> Result<bool, WorkbenchError> {
    use windows_sys::Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS},
        System::Registry::{
            RegCloseKey, RegOpenKeyExW, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE,
            KEY_WOW64_32KEY, KEY_WOW64_64KEY,
        },
    };
    for name in keys {
        let subkey: Vec<_> = format!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{name}")
            .encode_utf16()
            .chain([0])
            .collect();
        for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
            for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
                let mut key = std::ptr::null_mut();
                // SAFETY: fixed product keys are NUL terminated and the only
                // requested access is querying values. Close each opened key.
                let result = unsafe {
                    RegOpenKeyExW(hive, subkey.as_ptr(), 0, KEY_QUERY_VALUE | view, &mut key)
                };
                match result {
                    ERROR_SUCCESS => {
                        unsafe { RegCloseKey(key) };
                        return Ok(true);
                    }
                    ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => {}
                    _ => return Err(uncertain()),
                }
            }
        }
    }
    Ok(false)
}

#[cfg(windows)]
pub(super) fn observe(app: &str) -> Result<Option<(String, PathBuf)>, WorkbenchError> {
    use crate::store_upgrade::{StoreUpgradeDriver, WindowsStoreUpgradeDriver};
    let dirs = directories::BaseDirs::new().ok_or_else(uncertain)?;
    let local = dirs.data_local_dir();
    match app {
        "codex" => Ok(WindowsStoreUpgradeDriver
            .query_installed_store_codex()?
            .map(|package| (package.package_version, package.install_location))),
        "claude" => {
            let base = tx_engine::checked_path(&local.join("AnthropicClaude"))?;
            let mut roots = Vec::new();
            if base.try_exists()? {
                for entry in fs::read_dir(base)? {
                    let entry = entry?;
                    if entry
                        .file_name()
                        .to_string_lossy()
                        .to_ascii_lowercase()
                        .starts_with("app-")
                    {
                        roots.push(entry.path());
                    }
                }
            }
            verify_payload(
                registered(&["Claude", "AnthropicClaude"])?,
                &roots,
                "Claude.exe",
            )
        }
        "antigravity" => {
            let programs = std::env::var_os("ProgramW6432")
                .or_else(|| std::env::var_os("ProgramFiles"))
                .ok_or_else(uncertain)?;
            verify_payload(
                registered(&["Antigravity", "Antigravity_is1"])?,
                &[
                    local.join("Programs/Antigravity"),
                    local.join("Antigravity"),
                    PathBuf::from(programs).join("Antigravity"),
                ],
                "Antigravity.exe",
            )
        }
        _ => Err(uncertain()),
    }
}

#[cfg(target_os = "linux")]
pub(super) fn observe(app: &str) -> Result<Option<(String, PathBuf)>, WorkbenchError> {
    if app != "antigravity" {
        return Err(uncertain());
    }
    let mut installed = false;
    let mut found_manager = false;
    for (binary, args, missing) in [
        (
            "/usr/bin/dpkg-query",
            &["-W", "-f=${db:Status-Status}", "antigravity"][..],
            "dpkg-query: no packages found matching antigravity",
        ),
        (
            "/usr/bin/rpm",
            &["-q", "antigravity"][..],
            "package antigravity is not installed",
        ),
    ] {
        let binary = Path::new(binary);
        if !binary.try_exists()? {
            continue;
        }
        let output = std::process::Command::new(tx_engine::checked_path(binary)?)
            .env("LC_ALL", "C")
            .args(args)
            .output()?;
        found_manager = true;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        if output.status.success() {
            if stdout.trim() == "config-files" || stdout.trim() == "not-installed" {
                continue;
            }
            if stdout.trim() != "installed" && !stdout.starts_with("antigravity-") {
                return Err(uncertain());
            }
            installed = true;
        } else if output.status.code() != Some(1) || format!("{stdout}{stderr}").trim() != missing {
            return Err(uncertain());
        }
    }
    if !found_manager {
        return Err(uncertain());
    }
    verify_payload(
        installed,
        &[
            PathBuf::from("/opt/Antigravity"),
            PathBuf::from("/usr/share/antigravity"),
        ],
        "antigravity",
    )
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub(super) fn observe(_: &str) -> Result<Option<(String, PathBuf)>, WorkbenchError> {
    Err(uncertain())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{audit_store::AuditStore, path_guard::PathGuard};

    struct Stopped;
    impl ProcessProbe for Stopped {
        fn list_active_process_names(&self) -> Result<Vec<String>, String> {
            Ok(Vec::new())
        }
    }
    struct Interrupted(std::cell::Cell<bool>);
    impl NativeInstallerDriver for Interrupted {
        fn query_installed_version(&self, app: &str) -> installer::Result<Option<String>> {
            assert_eq!(app, "claude");
            Ok((!self.0.get()).then(|| "1.0.0".into()))
        }
        fn run_installer(
            &self,
            _: &Path,
            _: &str,
            _: &str,
        ) -> installer::Result<NativeExecOutcome> {
            panic!("unexpected install")
        }
        fn run_uninstaller(&self, _: &str) -> installer::Result<NativeExecOutcome> {
            assert!(!self.0.replace(true));
            Ok(NativeExecOutcome::Succeeded)
        }
    }

    #[test]
    fn native_recovery_resumes_legacy_cursor_with_only_the_verified_product_anchor() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let shared = SharedStateRoot::with_base_dir(base.join("state"));
        let app = "claude";
        let record = ManagedInstallRecord {
            install_id: "claude-native".into(),
            app_id: app.into(),
            kind: CatalogAppKind::Desktop,
            scope: "user".into(),
            install_method: InstallerKind::NativeInstaller,
            version: "1.0.0".into(),
            artifact_sha256: sha256_hex(b"fixture"),
            install_root: shared.base_dir().join("native-products/claude"),
            binary_path: None,
            system_product_id: Some(app.into()),
            owned_shortcuts: vec![],
            owned_path_entries: vec![],
            provenance: ManifestProvenance::UserSuppliedLocal {
                source_path: base.join("fixture"),
                manifest_sha256: sha256_hex(b"fixture"),
            },
            installed_at: "2026-01-01T00:00:00Z".into(),
            updated_at: "2026-01-01T00:00:00Z".into(),
        };
        upsert_managed_install(&shared, record.clone()).unwrap();
        let coord = OperationCoordinator::new(
            shared,
            PathGuard::empty(),
            AuditStore::open(base.join("audit.jsonl")),
            "fixture",
        );
        let selection = UninstallSelection::default();
        let id = &record.install_id;
        assert!(coord
            .preview_managed_uninstall(id, &selection, &[], &[])
            .is_err());
        let plan =
            build_uninstall_plan(&coord.shared_state, &record, &selection, &[], &[]).unwrap();
        let wizard = Interrupted(false.into());
        assert!(installer::execute_uninstall_plan_with_fault(
            &coord.shared_state,
            &plan,
            &selection,
            None,
            Some(&wizard),
            "original-operation",
            "fixture",
            &coord.audit_store,
            UninstallFault::BeforeDeleteAfterJournal
        )
        .is_err());
        assert!(wizard.0.get());
        let pending = coord
            .preview_managed_uninstall(id, &selection, &[], &[])
            .unwrap();
        assert!(pending.resuming_interrupted_tx);
        let execute = |observe| {
            coord.execute_reviewed_uninstall(
                id,
                &pending,
                &selection,
                &[],
                &[],
                &Stopped,
                UninstallFault::None,
                CrashPoint::None,
                observe,
            )
        };
        assert!(execute(|_| Err(uncertain())).is_err());
        assert!(coord.audit_store.list().unwrap().is_empty());
        assert!(coord
            .path_guard
            .validate_allowed(&record.install_root)
            .is_err());
        execute(|app| {
            assert_eq!(app, "claude");
            Ok(None)
        })
        .unwrap();
        assert!(coord
            .path_guard
            .validate_allowed(&record.install_root)
            .is_err());
        assert!(get_managed_install(&coord.shared_state, id)
            .unwrap()
            .is_none());
        assert_eq!(coord.audit_store.list().unwrap().len(), 1);
    }

    #[test]
    fn native_recovery_needs_matching_registration_and_an_unambiguous_body() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let dirs = [base.join("a"), base.join("b")];
        let probe = |registered| verify_payload(registered, &dirs, "client.exe");
        assert!(probe(false).unwrap().is_none());
        assert!(probe(true).is_err());
        for root in &dirs {
            fs::create_dir_all(root.join("resources")).unwrap();
            fs::write(root.join("client.exe"), b"fixture").unwrap();
            assert!(probe(true).is_err());
            let mut builder = asar_core::fixture::AsarFixtureBuilder::new();
            builder.with_package_version("fixture", "1.0.0");
            builder
                .write_to_disk(&root.join("resources/app.asar"))
                .unwrap();
            assert!(probe(false).is_err());
            if root == &dirs[0] {
                assert_eq!(probe(true).unwrap().unwrap().0, "1.0.0");
            }
        }
        assert!(probe(true).is_err());
    }
}
