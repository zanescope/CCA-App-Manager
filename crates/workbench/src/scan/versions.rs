//! Read-only physical version evidence. It is never installer, signature or
//! mutation authorization. In particular the identity in an MSIX manifest
//! describes a wrapper, not the release in the client's app.asar.
use super::*;
use crate::{
    coordinator::{OperationCoordinator, RegisteredPortableEntry},
    path_guard::DetectedRoot,
    TargetApp,
};
use binary_inspect::{Image, PeAbi};
use serde::{Deserialize, Serialize};
use std::fs;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct ClientVersionInfo {
    pub app: TargetApp,
    pub instance_id: Option<String>,
    pub install_root: String,
    pub track: String,
    pub install_kind: String,
    pub channel: String,
    pub active: bool,
    pub app_version: Option<String>,
    pub package_version: Option<String>,
    pub source_package_version: Option<String>,
    /// Eligibility hint only. The review rechecks the registry and embedded
    /// executable hashes on disk and never trusts this field as authority.
    #[serde(default)]
    pub legacy_registered: bool,
    pub inferred_version: Option<String>,
    pub package_format: Option<String>,
    pub artifact_sha256: Option<String>,
    pub architecture: Option<String>,
    pub package_architecture: Option<String>,
    pub app_source: String,
    pub package_source: String,
    pub evidence: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PortableOrigin {
    root_id: String,
    app: String,
    primary_sha256: String,
    package_version: Option<String>,
    architecture: Option<String>,
    format: String,
    artifact_sha256: Option<String>,
}

pub(super) fn release(input: &str) -> Option<String> {
    if input.len() > 128 {
        return None;
    }
    installer::compare_dotted_versions(input, input)?;
    let version = input
        .trim()
        .strip_prefix(['v', 'V'])
        .unwrap_or(input.trim());
    Some(version.to_owned())
}

pub(crate) fn package_identity(
    root: &Path,
    app: &str,
) -> Option<installer::archive::InstalledAppxIdentity> {
    let name = match app {
        "codex" => "OpenAI.Codex",
        "claude" => "Claude",
        _ => return None,
    };
    let manifest = installer::archive::read_appx_manifest_identity(root)?;
    (manifest.name.eq_ignore_ascii_case(name) && valid_package(&manifest.version))
        .then_some(manifest)
}

fn package_arch(raw: Option<&str>) -> Option<String> {
    let arch = raw?.to_ascii_lowercase();
    matches!(arch.as_str(), "arm64" | "x64" | "x86" | "arm" | "neutral").then_some(arch)
}

fn verified_member(root: &Path, member: &Path) -> Option<PathBuf> {
    let physical = tx_engine::checked_path(member).ok()?;
    (physical.starts_with(root) && physical.is_file()).then_some(physical)
}

fn program_arch(path: &Path) -> Option<String> {
    let mut file = fs::File::open(path).ok()?;
    Some(
        match binary_inspect::runtime_image(&mut file).ok()? {
            Image::Windows(PeAbi::X64) | Image::LinuxX64 | Image::MacX64 => "x64",
            Image::Windows(PeAbi::Arm64) | Image::LinuxArm64 | Image::MacArm64 => "arm64",
            Image::Windows(PeAbi::Arm64Ec) => "arm64ec",
            Image::Windows(PeAbi::Arm64X) => "arm64x",
            Image::MacUniversal => "universal",
        }
        .into(),
    )
}

fn portable_origin(
    target: &InstallTargetFiles,
    primary_sha256: &str,
    manifest: Option<installer::archive::InstalledAppxIdentity>,
    format: &str,
    artifact_sha256: Option<String>,
) -> Option<serde_json::Value> {
    let (_, root_id) = tx_engine::canonical_install_root_id(&target.install_root).ok()?;
    serde_json::to_value(PortableOrigin {
        app: target.app.clone(),
        root_id,
        primary_sha256: primary_sha256.into(),
        architecture: manifest
            .as_ref()
            .and_then(|m| package_arch(m.architecture.as_deref())),
        package_version: manifest.map(|m| m.version),
        format: format.into(),
        artifact_sha256,
    })
    .ok()
}

/// Called by the original publication paths only. Claude copies the entire
/// package, whereas Codex deliberately flattens app/ and omits the wrapper.
pub(crate) fn clone_origin(
    target: &InstallTargetFiles,
    source: &Path,
    primary_sha256: &str,
) -> Option<serde_json::Value> {
    let package = if target.app == "claude" {
        package_identity(&target.install_root, "claude")?
    } else {
        // The source may have updated or disappeared before recovery. Never
        // attribute a newer registration to a previously staged copy.
        let root = tx_engine::checked_path(source).ok()?;
        let manifest = package_identity(&root, "codex")?;
        let payload = resolve_codex_payload_root(&root).ok()?;
        let primary = verified_member(&root, &payload.join("resources/app.asar"))?;
        if tx_engine::file_sha256_hex(&primary).ok()? != primary_sha256 {
            return None;
        }
        manifest
    };
    portable_origin(target, primary_sha256, Some(package), "msix", None)
}

/// A Store clone's "artifact" is the primary ASAR hash, not an installer
/// digest. Only a real package publication can supply an artifact SHA.
pub(crate) fn archive_origin(
    owner: &OperationCoordinator,
    target: &InstallTargetFiles,
) -> Option<serde_json::Value> {
    let root = tx_engine::checked_path(&target.install_root).ok()?;
    let asar = verified_member(&root, &target.primary_asar)?;
    let mut records = installer::list_managed_installs(&owner.shared_state)
        .ok()?
        .into_iter()
        .filter(|r| {
            r.app_id == target.app
                && r.kind == installer::CatalogAppKind::Desktop
                && r.install_method == installer::InstallerKind::PortableZip
                && tx_engine::checked_path(&r.install_root).ok().as_ref() == Some(&root)
        });
    let record = records.next()?;
    if records.next().is_some() || !tx_engine::is_sha256_hex(&record.artifact_sha256) {
        return None;
    }
    let version = asar_core::open_header(&asar)
        .ok()?
        .extract_package_version()?;
    if installer::compare_dotted_versions(&version, &record.version)
        != Some(std::cmp::Ordering::Equal)
    {
        return None;
    }
    let primary = tx_engine::file_sha256_hex(&asar).ok()?;
    if primary.eq_ignore_ascii_case(&record.artifact_sha256) {
        return None;
    }
    let package = package_identity(&root, &target.app);
    // A locally imported ZIP may carry an original Store app's manifest.
    // The wrapper number is real evidence, but the imported bytes are a ZIP.
    let format = match &record.provenance {
        installer::ManifestProvenance::UserSuppliedLocal { source_path, .. }
            if source_path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("zip")) =>
        {
            "zip"
        }
        // Cached artifacts end in .verified. An AppX manifest alone can
        // survive repacking into an ordinary ZIP. The original package must
        // still have its OPC container metadata before we call it MSIX.
        _ if package.is_some()
            && verified_member(&root, &root.join("[Content_Types].xml")).is_some()
            && verified_member(&root, &root.join("AppxBlockMap.xml")).is_some()
            && verified_member(&root, &root.join("AppxSignature.p7x")).is_some() =>
        {
            "msix"
        }
        _ => "zip",
    };
    portable_origin(
        target,
        &primary,
        package,
        format,
        Some(record.artifact_sha256),
    )
}

#[derive(Clone, Copy)]
enum Proof {
    Scan,
    Fresh,
}

impl PortableOrigin {
    fn matches(
        &self,
        owner: &OperationCoordinator,
        root: &Path,
        primary: &Path,
        app: TargetApp,
        proof: Proof,
    ) -> bool {
        let Ok((id, state)) = owner.shared_state.install_dir_for(root) else {
            return false;
        };
        let Ok(state) = tx_engine::checked_path(&state) else {
            return false;
        };
        if id != self.root_id
            || self.app != app.as_str()
            || !tx_engine::is_sha256_hex(&self.primary_sha256)
            || self.artifact_sha256.as_deref().is_some_and(|sha| {
                !tx_engine::is_sha256_hex(sha) || sha.eq_ignore_ascii_case(&self.primary_sha256)
            })
            || !matches!(self.format.as_str(), "msix" | "zip")
            || self
                .package_version
                .as_deref()
                .is_some_and(|v| !valid_package(v))
            || (self.format == "msix" && self.package_version.is_none())
        {
            return false;
        }
        let live = match proof {
            Proof::Scan => {
                #[cfg(windows)]
                owner.scan_digests.load_once(owner.shared_state.base_dir());
                owner.scan_digests.digest(primary).ok()
            }
            Proof::Fresh => tx_engine::file_sha256_hex(primary).ok(),
        };
        let Some(live) = live else { return false };
        if live == self.primary_sha256 {
            return true;
        }
        // A legitimate localization rewrites app.asar. Bind only when the
        // active v1 backup ties this very live output to the receipt's input.
        electron_state::load_active_backup(&state.join("backups"))
            .ok()
            .flatten()
            .is_some_and(|backup| {
                !backup.archived
                    && backup.root_id == id
                    && backup.app == app.as_str()
                    && backup.last_patched_files.get("primary_asar") == Some(&live)
                    && backup.files.iter().any(|file| {
                        file.role == "primary_asar"
                            && file.original_sha256 == self.primary_sha256
                            && root.join(&file.relative_path) == primary
                            && (matches!(proof, Proof::Scan) || {
                                let original = electron_state::baseline::backup_stored_file_path(
                                    &state.join("backups"),
                                    &backup.backup_id,
                                    &file.stored_filename,
                                );
                                tx_engine::checked_path(&original).is_ok_and(|p| p == original)
                                    && tx_engine::file_sha256_hex(&original)
                                        .is_ok_and(|digest| digest == self.primary_sha256)
                            })
                    })
            })
    }
}

fn valid_package(raw: &str) -> bool {
    raw.split('.').count() == 4
        && raw.split('.').all(|part| {
            !part.is_empty()
                && part.bytes().all(|b| b.is_ascii_digit())
                && part.parse::<u16>().is_ok()
        })
}

pub(super) struct Client<'a> {
    pub app: TargetApp,
    pub active: Option<&'a str>,
    pub kind: &'a str,
    pub options: &'a [ClaudeInstallOption],
}

struct Candidate<'a> {
    app: TargetApp,
    path: &'a Path,
    kind: &'a str,
    option: Option<&'a ClaudeInstallOption>,
    target: Option<&'a InstallTargetFiles>,
    registration: Option<&'a RegisteredPortableEntry>,
    active: bool,
}

impl Candidate<'_> {
    fn version(&self, owner: &OperationCoordinator) -> ClientVersionInfo {
        let app = self.app;
        let name = app.as_str();
        let channel = match self.kind {
            "msix-store" => "store",
            // The historical Linux adapter uses linux-portable even for
            // package-manager installs in /opt and /usr/share.
            "portable" | "windows-portable" => "portable",
            _ => "native",
        };
        let track = self.option.map_or(channel, |option| option.track.as_str());
        let mut info = ClientVersionInfo {
            app,
            instance_id: None,
            install_root: self.path.display().to_string(),
            install_kind: self.kind.into(),
            track: track.into(),
            channel: channel.into(),
            active: self.active,
            architecture: None,
            app_version: None,
            package_version: None,
            source_package_version: None,
            legacy_registered: app == TargetApp::Codex
                && channel == "portable"
                && self
                    .registration
                    .is_some_and(|r| r.version_evidence.is_none()),
            inferred_version: None,
            package_format: None,
            artifact_sha256: None,
            package_architecture: None,
            app_source: "unknown".into(),
            package_source: "unknown".into(),
            evidence: "unknown".into(),
        };
        let Ok((root, id)) = tx_engine::canonical_install_root_id(self.path) else {
            return info;
        };
        info.instance_id = Some(id);
        if !root.is_dir() {
            return info;
        }
        let mut conflict = false;
        let mac = self.kind == "macos-app";
        let primary = self
            .target
            .map(|target| target.primary_asar.clone())
            .unwrap_or_else(|| {
                root.join(if mac {
                    "Contents/Resources/app.asar"
                } else if channel == "store" {
                    "app/resources/app.asar"
                } else {
                    "resources/app.asar"
                })
            });
        let primary = verified_member(&root, &primary).filter(|path| {
            path.file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("app.asar"))
        });
        if let Some(version) = primary
            .as_deref()
            .and_then(|path| asar_core::open_header(path).ok())
            .and_then(|p| p.extract_package_version())
            .and_then(|v| release(&v))
        {
            info.app_source = "asar".into();
            info.app_version = Some(version);
        }
        if name == "claude" && self.kind == "official-installer" {
            info.inferred_version = root
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|s| s.strip_prefix("app-"))
                .and_then(release);
        }
        let mut exe = self.target.and_then(|t| t.exe_path.clone()).or_else(|| {
            self.option
                .and_then(|o| o.exe_path.as_deref().map(PathBuf::from))
        });
        if mac {
            let meta = macos::read_info(&root).filter(|(bytes, _)| {
                asar_core::read_macos_plist_bundle_id(bytes)
                    .ok()
                    .flatten()
                    .as_deref()
                    == macos::identity(name)
            });
            if let Some((_, plist)) = meta {
                if let Some(version) = macos::release_version(&plist) {
                    match info.app_version.as_deref() {
                        Some(current) => {
                            conflict = installer::compare_dotted_versions(current, &version)
                                != Some(std::cmp::Ordering::Equal)
                        }
                        None => {
                            info.app_version = Some(version);
                            info.app_source = "bundle".into();
                        }
                    }
                }
                if let Some(dict) = plist.as_dictionary() {
                    info.package_version = dict
                        .get("CFBundleVersion")
                        .and_then(plist::Value::as_string)
                        .and_then(release);
                    if info.package_version.is_some() {
                        info.package_source = "bundle".into();
                    }
                    exe = dict
                        .get("CFBundleExecutable")
                        .and_then(plist::Value::as_string)
                        .filter(|s| {
                            matches!(
                                (name, *s),
                                ("codex", "Codex" | "ChatGPT")
                                    | ("claude", "Claude")
                                    | ("antigravity", "Antigravity")
                            )
                        })
                        .map(|s| root.join("Contents/MacOS").join(s));
                }
            } else {
                conflict = true;
            }
        } else if matches!(channel, "store" | "portable")
            && matches!(app, TargetApp::Claude | TargetApp::Codex)
        {
            if let Some(identity) = package_identity(&root, name) {
                info.package_source = "appx".into();
                info.package_format = Some("msix".into());
                info.package_architecture = package_arch(identity.architecture.as_deref());
                if channel == "portable" {
                    info.source_package_version = Some(identity.version);
                } else {
                    info.package_version = Some(identity.version);
                }
            } else if root.join("AppxManifest.xml").try_exists().unwrap_or(false) {
                conflict = true;
            }
            if channel == "store" && exe.is_none() {
                exe = if name == "claude" {
                    Some(root.join("app/Claude.exe"))
                } else {
                    resolve_codex_payload_root(&root)
                        .ok()
                        .and_then(|p| resolve_codex_main_exe(&root, &p))
                };
            }
        }
        info.architecture = exe
            .as_deref()
            .and_then(|path| verified_member(&root, path))
            .as_deref()
            .and_then(program_arch);
        if channel == "portable" {
            if let Some(raw) = self
                .registration
                .and_then(|entry| entry.version_evidence.as_ref())
            {
                let captured = serde_json::from_value::<PortableOrigin>(raw.clone())
                    .ok()
                    .filter(|stamp| {
                        primary
                            .as_deref()
                            .is_some_and(|p| stamp.matches(owner, &root, p, app, Proof::Scan))
                            && info
                                .source_package_version
                                .as_deref()
                                .is_none_or(|v| Some(v) == stamp.package_version.as_deref())
                            && info
                                .package_architecture
                                .as_ref()
                                .zip(stamp.architecture.as_ref())
                                .is_none_or(|(a, b)| a == b)
                    });
                if let Some(source) = captured.filter(|_| !conflict) {
                    if info.source_package_version.is_none() {
                        info.package_source = "receipt".into();
                    }
                    info.source_package_version = source.package_version;
                    info.package_architecture = info
                        .package_architecture
                        .or_else(|| package_arch(source.architecture.as_deref()));
                    info.package_format = Some(source.format);
                    info.artifact_sha256 = source.artifact_sha256;
                } else {
                    conflict = true;
                    info.package_source = "unknown".into();
                    info.source_package_version = None;
                    info.package_architecture = None;
                    info.package_format = None;
                }
            }
        }
        info.evidence = if conflict {
            "conflict"
        } else if info.app_version.is_some() {
            "known"
        } else if info.package_version.is_some() || info.source_package_version.is_some() {
            "packageOnly"
        } else if info.inferred_version.is_some() {
            "inferred"
        } else {
            "unknown"
        }
        .into();
        info
    }
}

/// Keep secondary Store registrations and unselected portable copies apart.
/// Describing a path does not grant a selector or a PathGuard permission.
pub(super) fn inventory(
    owner: &OperationCoordinator,
    roots: &[DetectedRoot],
    targets: &[InstallTargetFiles],
    registered: &[RegisteredPortableEntry],
    clients: &[Client<'_>],
) -> Vec<ClientVersionInfo> {
    // Only these three display inventories are independent. Joining in
    // input order preserves the selected copy and the public row order.
    if clients.len() == 3 {
        return std::thread::scope(|scope| {
            let workers = clients
                .iter()
                .map(|client| {
                    scope.spawn(move || {
                        inventory_for_client(owner, roots, targets, registered, client)
                    })
                })
                .collect::<Vec<_>>();
            let mut rows = Vec::new();
            for worker in workers {
                rows.extend(
                    worker
                        .join()
                        .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
                );
            }
            rows
        });
    }
    clients
        .iter()
        .flat_map(|client| inventory_for_client(owner, roots, targets, registered, client))
        .collect()
}

fn inventory_for_client(
    owner: &OperationCoordinator,
    roots: &[DetectedRoot],
    targets: &[InstallTargetFiles],
    registered: &[RegisteredPortableEntry],
    client: &Client<'_>,
) -> Vec<ClientVersionInfo> {
    // Scope keys to one scan. The same path is often present in the
    // active selection, the option list, the targets and the registry.
    // Never reuse this comparison key for permissions or file proofs.
    let mut keys = std::collections::HashMap::<std::ffi::OsString, String>::new();
    let mut normalize = |p: &Path| {
        keys.entry(p.as_os_str().to_owned())
            .or_insert_with(|| normalized_scan_path_key(p))
            .clone()
    };
    let mut rows = Vec::new();
    let app = client.app.as_str();
    let active = client.active.map(Path::new).map(&mut normalize);
    let mut seen = HashSet::new();
    let options = client.options;
    for (path, read_only) in roots
        .iter()
        .filter(|r| r.app == app)
        .map(|r| (r.path.as_path(), r.read_only))
        .chain(
            options
                .iter()
                .map(|o| (Path::new(&o.install_root), o.install_kind == "msix-store")),
        )
    {
        let key = normalize(path);
        if !seen.insert(key.clone()) {
            continue;
        }
        let mut matches = |p: &Path| normalize(p) == key;
        let option = options.iter().find(|o| matches(Path::new(&o.install_root)));
        let selected = active.as_ref() == Some(&key);
        let kind = if selected {
            client.kind
        } else if let Some(o) = option {
            o.install_kind.as_str()
        } else if read_only {
            "msix-store"
        } else {
            "portable"
        };
        let target = targets
            .iter()
            .find(|t| t.app == app && matches(&t.install_root));
        let registration = registered
            .iter()
            .rev()
            .find(|entry| entry.app == app && matches(Path::new(&entry.install_root)));
        rows.push(
            Candidate {
                app: client.app,
                path,
                kind,
                option,
                target,
                registration,
                active: selected,
            }
            .version(owner),
        );
    }
    rows
}

/// Strict, read-only review of the selected portable copy. Scan cache hits
/// and versions from another registered Store installation cannot authorize
/// a rollback. A historical ZIP can legitimately have no MSIX evidence.
pub(crate) fn codex_portable_origin(
    owner: &OperationCoordinator,
    root: &Path,
) -> Result<Option<String>, WorkbenchError> {
    portable_origin_for_review(owner, root, TargetApp::Codex, None)
}

pub(crate) fn claude_portable_origin(
    owner: &OperationCoordinator,
    root: &Path,
    primary: &Path,
) -> Result<Option<String>, WorkbenchError> {
    portable_origin_for_review(owner, root, TargetApp::Claude, Some(primary))
}

fn portable_origin_for_review(
    owner: &OperationCoordinator,
    root: &Path,
    app: TargetApp,
    primary: Option<&Path>,
) -> Result<Option<String>, WorkbenchError> {
    let changed = || {
        WorkbenchError::new(
            ErrorCode::IntegrityMismatch,
            "便携副本的来源记录与当前安装不一致，请重新扫描并核对安装目录。",
        )
    };
    let root = tx_engine::checked_path(root)?;
    owner.path_guard.reject_read_only_overlap(&root)?;
    tx_engine::checked_path(
        &owner
            .shared_state
            .base_dir()
            .join("registered-installations.json"),
    )?;
    let registry = owner.load_registered_portable_installations_checked()?;
    let mut matches = registry.iter().filter(|r| {
        r.app == app.as_str()
            && normalized_scan_path_key(Path::new(&r.install_root))
                == normalized_scan_path_key(&root)
    });
    let registration = matches.next();
    if matches.next().is_some() {
        return Err(changed());
    }
    let manifest_path = tx_engine::checked_path(&root.join("AppxManifest.xml"))?;
    let manifest = if manifest_path.try_exists()? {
        Some(package_identity(&root, app.as_str()).ok_or_else(changed)?)
    } else {
        None
    };
    let raw = registration.and_then(|r| r.version_evidence.as_ref());
    if raw.is_none() && manifest.is_none() {
        return Ok(None);
    }
    let primary = match primary {
        Some(path) => verified_member(&root, path),
        None => {
            let payload = resolve_codex_payload_root(&root).map_err(|_| changed())?;
            verified_member(&root, &payload.join("resources/app.asar"))
        }
    }
    .ok_or_else(changed)?;
    if let Some(record) = registration {
        if verified_member(&root, Path::new(&record.primary_asar)).as_ref() != Some(&primary) {
            return Err(changed());
        }
    }
    let Some(raw) = raw else {
        return Ok(manifest.map(|m| m.version));
    };
    let source: PortableOrigin = serde_json::from_value(raw.clone()).map_err(|_| changed())?;
    if !source.matches(owner, &root, &primary, app, Proof::Fresh)
        || manifest.as_ref().is_some_and(|m| {
            Some(&m.version) != source.package_version.as_ref()
                || package_arch(m.architecture.as_deref())
                    .zip(source.architecture.as_ref())
                    .is_some_and(|(a, b)| &a != b)
        })
    {
        return Err(changed());
    }
    tx_engine::checked_path(&owner.shared_state.base_dir().join("managed-installs.json"))?;
    let records = installer::list_managed_installs(&owner.shared_state)?;
    let mut bound = records.iter().filter(|r| {
        r.app_id == app.as_str()
            && r.kind == installer::CatalogAppKind::Desktop
            && r.install_method == installer::InstallerKind::PortableZip
            && tx_engine::checked_path(&r.install_root).ok().as_ref() == Some(&root)
    });
    let approved = bound.next().ok_or_else(changed)?;
    if bound.next().is_some()
        || !approved.artifact_sha256.eq_ignore_ascii_case(
            source
                .artifact_sha256
                .as_ref()
                .unwrap_or(&source.primary_sha256),
        )
    {
        return Err(changed());
    }
    Ok(source.package_version)
}
