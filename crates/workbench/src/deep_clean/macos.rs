//! Only independently identified desktop bundles can be moved to the system Trash.
//! Never use a client-supplied path or fall back to recursive removal.
use super::*;
use crate::scan::macos::{identity, names, read_info};

pub(super) const KEYCHAIN_NOTICE: &str =
    "已保留钥匙串。无法按服务名确认具体账号，请在“钥匙串访问”中单独核对。";

pub(super) struct Bundle {
    pub path: PathBuf,
    pub group: String,
    pub label: String,
}

fn metadata(path: &Path, directory: bool) -> Option<fs::Metadata> {
    let meta = fs::symlink_metadata(path).ok()?;
    let valid = if directory {
        meta.is_dir()
    } else {
        meta.is_file() && meta.len() > 0
    };
    if !valid
        || !path.is_absolute()
        || has_symlink_or_reparse_ancestor(path)
        || is_symlink_or_reparse(path).unwrap_or(true)
    {
        return None;
    }
    Some(meta)
}

fn stamp(meta: &fs::Metadata) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        format!(
            "{}:{}:{}:{}:{}",
            meta.dev(),
            meta.ino(),
            meta.ctime(),
            meta.ctime_nsec(),
            meta.len()
        )
    }
    #[cfg(not(unix))]
    {
        format!("{:?}:{}", meta.modified(), meta.len())
    }
}

fn identify(app: TargetApp, path: PathBuf, user: bool) -> Option<Bundle> {
    let bundle = metadata(&path, true)?;
    metadata(&path.join("Contents/Info.plist"), false)?;
    let (bytes, plist) = read_info(&path)?;
    let expected = identity(app_name(app))?;
    if asar_core::read_macos_plist_bundle_id(&bytes)
        .ok()
        .flatten()
        .as_deref()
        != Some(expected)
    {
        return None;
    }
    let executable = plist
        .as_dictionary()?
        .get("CFBundleExecutable")?
        .as_string()?;
    if !matches!(
        (app, executable),
        (TargetApp::Claude, "Claude")
            | (TargetApp::Codex, "Codex" | "ChatGPT")
            | (TargetApp::Antigravity, "Antigravity")
    ) {
        return None;
    }
    let executable = metadata(&path.join("Contents/MacOS").join(executable), false)?;
    let resources = path.join("Contents/Resources");
    let mut archives = Vec::new();
    for name in ["app.asar", "ion-dist.asar"] {
        if name == "ion-dist.asar" && app != TargetApp::Claude {
            continue;
        }
        let archive = resources.join(name);
        match fs::symlink_metadata(&archive) {
            Ok(_) => {
                let file = metadata(&archive, false)?;
                let header = asar_core::open_header(&archive).ok()?.header_sha256();
                archives.push(format!("{name}:{}:{header}", stamp(&file)));
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return None,
        }
    }
    if archives.is_empty() {
        return None;
    }
    // Bind the approval to this physical installation, including same-size replacements.
    let identity = sha256_hex(
        format!(
            "{}\0{}\0{}\0{}\0{}",
            path.to_str()?,
            stamp(&bundle),
            sha256_hex(&bytes),
            stamp(&executable),
            archives.join(",")
        )
        .as_bytes(),
    );
    let scope = if user { "个人" } else { "系统" };
    Some(Bundle {
        label: format!("{scope}应用程序 · {}", path.file_name()?.to_str()?),
        path,
        group: format!("macos:{identity}"),
    })
}

pub(super) fn bundles(app: TargetApp, dirs: &HostDirs) -> Vec<Bundle> {
    let names = names(app_name(app));
    dirs.applications_dirs
        .iter()
        .flat_map(|root| {
            let user = dirs
                .home_dir
                .as_ref()
                .is_some_and(|home| root == &home.join("Applications"));
            names
                .iter()
                .filter_map(move |name| identify(app, root.join(name), user))
        })
        .collect()
}

pub(super) fn move_to_trash(
    app: TargetApp,
    dirs: &HostDirs,
    item: &DeepCleanPlanItem,
    backend: &dyn SystemTraceBackend,
) -> Result<(), WorkbenchError> {
    let bundle = bundles(app, dirs)
        .into_iter()
        .find(|b| b.path == Path::new(&item.target) && Some(&b.group) == item.body_group.as_ref())
        .ok_or_else(|| WorkbenchError::precondition("应用包身份或路径已变化，请重新扫描。"))?;
    backend.trash_bundle(app, &bundle.path, &bundle.group)
}

#[cfg(target_os = "macos")]
pub(super) fn trash(app: TargetApp, path: &Path, group: &str) -> Result<(), WorkbenchError> {
    use objc2_foundation::{NSFileManager, NSURL};
    // Pin the filesystem object first. A rename between the last identity
    // check and Foundation's operation must not select a replacement by name.
    let changed =
        || WorkbenchError::precondition("无法确认应用包身份或路径，请在 Finder 中核对后重新扫描。");
    let url = NSURL::from_directory_path(path)
        .and_then(|url| url.fileReferenceURL())
        .filter(|url| url.isFileReferenceURL())
        .ok_or_else(changed)?;
    if identify(app, path.to_owned(), false).is_none_or(|bundle| bundle.group != group)
        || url.filePathURL().and_then(|p| p.to_file_path()).as_deref() != Some(path)
    {
        return Err(changed());
    }
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url, None)
        .map_err(|_| {
            WorkbenchError::new(
                ErrorCode::Permission,
                "无法移到废纸篓。请在 Finder 中核对应用及权限，手动移到废纸篓后重新扫描。",
            )
        })
}
