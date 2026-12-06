use std::{
    ffi::OsStr,
    io,
    os::fd::{AsRawFd, OwnedFd},
    path::{Component, PathBuf},
};

use rustix::{
    fs::{self as unix_fs, AtFlags, Mode, OFlags, RenameFlags},
    io::Errno,
};

use super::{
    fs, read_manifest_name, validate_package_name, AntigravityAppPluginInstallResult, ErrorCode,
    OperationCoordinator, OperationPhase, Path, WorkbenchError,
};

const DIRECTORY: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
const TRAVERSE: OFlags = DIRECTORY.union(OFlags::PATH);

fn directory_error(error: Errno) -> WorkbenchError {
    match error {
        Errno::LOOP | Errno::NOTDIR => WorkbenchError::new(
            ErrorCode::UnsafePath,
            "Antigravity 插件目录须为当前用户下的普通目录。",
        ),
        _ => io::Error::from(error).into(),
    }
}

fn open_home(path: &Path) -> Result<OwnedFd, WorkbenchError> {
    let mut directory = unix_fs::open("/", TRAVERSE, Mode::empty()).map_err(directory_error)?;
    let mut components = path.components();
    if !matches!(components.next(), Some(Component::RootDir)) {
        return Err(WorkbenchError::new(
            ErrorCode::UnsafePath,
            "用户目录路径无效。",
        ));
    }
    for component in components {
        let Component::Normal(name) = component else {
            return Err(WorkbenchError::new(
                ErrorCode::UnsafePath,
                "用户目录路径无效。",
            ));
        };
        directory =
            unix_fs::openat(&directory, name, TRAVERSE, Mode::empty()).map_err(directory_error)?;
    }
    unix_fs::openat(&directory, ".", DIRECTORY, Mode::empty()).map_err(directory_error)
}

fn open_directory(parent: &OwnedFd, name: &OsStr, create: bool) -> Result<OwnedFd, WorkbenchError> {
    let open = || unix_fs::openat(parent, name, DIRECTORY, Mode::empty());
    match open() {
        Err(Errno::NOENT) if create => {
            match unix_fs::mkdirat(parent, name, Mode::RUSR | Mode::WUSR | Mode::XUSR) {
                Ok(()) => unix_fs::fsync(parent).map_err(directory_error)?,
                Err(Errno::EXIST) => (),
                Err(error) => return Err(directory_error(error)),
            }
            open().map_err(directory_error)
        }
        result => result.map_err(directory_error),
    }
}

fn open_config(home: &OwnedFd, create: bool) -> Result<OwnedFd, WorkbenchError> {
    let gemini = open_directory(home, OsStr::new(".gemini"), create)?;
    open_directory(&gemini, OsStr::new("config"), create)
}

// The archive extractor uses paths. Anchor them to the open Linux directory so a
// renamed parent or a replacement symlink cannot redirect reads, writes or cleanup.
fn directory_path(directory: &OwnedFd) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", directory.as_raw_fd()))
}

fn manifest_name(directory: &OwnedFd) -> Option<String> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let file = unix_fs::openat(directory, "plugin.json", flags, Mode::empty()).ok()?;
    read_manifest_name(file.into())
}

fn plugin_already_present(directory: &OwnedFd, name: &str) -> Result<bool, WorkbenchError> {
    match unix_fs::statat(directory, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(_) => return Ok(true),
        Err(Errno::NOENT) => (),
        Err(error) => return Err(directory_error(error)),
    }
    for entry in fs::read_dir(directory_path(directory))? {
        let name_on_disk = entry?.file_name();
        let Ok(plugin) = open_directory(directory, &name_on_disk, false) else {
            continue;
        };
        if manifest_name(&plugin).as_deref() == Some(name)
            || open_directory(&plugin, OsStr::new(".antigravity-plugin"), false)
                .ok()
                .and_then(|metadata| manifest_name(&metadata))
                .as_deref()
                == Some(name)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn same_directory(left: &OwnedFd, right: &OwnedFd) -> Result<bool, WorkbenchError> {
    let left = unix_fs::fstat(left).map_err(directory_error)?;
    let right = unix_fs::fstat(right).map_err(directory_error)?;
    Ok((left.st_dev, left.st_ino) == (right.st_dev, right.st_ino))
}

impl OperationCoordinator {
    pub fn install_antigravity_app_plugin(
        &self,
        home: &Path,
        name: &str,
        archive: &[u8],
    ) -> Result<AntigravityAppPluginInstallResult, WorkbenchError> {
        use AntigravityAppPluginInstallResult::{AlreadyExists, Installed};

        validate_package_name(name)?;
        let home_directory = open_home(home)?;
        let plugins_name = OsStr::new("plugins");
        let tx_id = tx_engine::next_tx_id("agy-plugin");
        let phase = self.operation_tracker.enter(
            "安装 Antigravity App 插件",
            &tx_id,
            OperationPhase::Preparing,
        );
        phase.checkpoint()?;
        let _lock = self.shared_state.try_acquire_lock(
            &home.join(".gemini/config/plugins"),
            &self.flavor_id,
            &tx_id,
            "antigravity-app-plugin-install",
        )?;
        let config = open_config(&home_directory, true)?;
        let plugins = open_directory(&config, plugins_name, true)?;
        if plugin_already_present(&plugins, name)? {
            return Ok(AlreadyExists);
        }

        let staged = tempfile::Builder::new()
            .prefix(".cca-plugin-")
            .tempdir_in(directory_path(&config))?;
        let staged_name = staged.path().file_name().expect("staging has a name");
        let staged_directory = open_directory(&config, staged_name, false)?;
        installer::extract_zip_bytes_safely(
            archive,
            staged.path(),
            installer::ExtractLimits::default(),
        )?;
        tx_engine::ensure_tree_has_no_links(staged.path())?;
        if manifest_name(&staged_directory).as_deref() != Some(name) {
            return Err(WorkbenchError::precondition("插件清单与目标名称不匹配。"));
        }

        let current = open_config(&open_home(home)?, false)?;
        if !same_directory(&config, &current)?
            || !same_directory(&plugins, &open_directory(&current, plugins_name, false)?)?
            || !same_directory(
                &staged_directory,
                &open_directory(&config, staged_name, false)?,
            )?
        {
            return Err(WorkbenchError::precondition("插件目录已变更。"));
        }
        if plugin_already_present(&plugins, name)? {
            return Ok(AlreadyExists);
        }
        phase.transition(OperationPhase::Committing)?;
        match unix_fs::renameat_with(&config, staged_name, &plugins, name, RenameFlags::NOREPLACE) {
            Ok(()) => {
                // The staging name no longer belongs to this transaction.
                let _ = staged.keep();
                unix_fs::fsync(&plugins).map_err(directory_error)?;
                unix_fs::fsync(&config).map_err(directory_error)?;
                Ok(Installed)
            }
            Err(Errno::EXIST) => Ok(AlreadyExists),
            Err(error) => Err(directory_error(error)),
        }
    }
}
