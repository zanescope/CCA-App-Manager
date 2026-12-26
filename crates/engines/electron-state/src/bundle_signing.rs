//! Prepare and verify the complete private bundle before handing its final bytes to the WAL.
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use tx_engine::{file_sha256_hex, sha256_hex, StagedFileWrite, StagedPayload, TargetLockGuard};

use crate::baseline::reject_linked_members;
mod backup;
use crate::{
    BackupFileEntry, BackupSetManifest, InstallStateError, InstallTargetFiles, MacosBundleSyncMode,
    Result,
};
pub(crate) use backup::recover_backup_expansion;
mod policy;
pub(crate) use policy::{executable_bundle, validate_signature_source};
pub use policy::{macos_bundle_write_restriction, preflight_macos_bundle_write};

/// The signer only receives an isolated bundle with synchronized ASAR and integrity metadata.
pub trait PreCommitBundleSigner: Send + Sync {
    fn requires_signing(&self) -> bool {
        true
    }
    fn applies_to(&self, _bundle: &Path) -> Result<bool> {
        Ok(self.requires_signing())
    }
    fn verify_source(
        &self,
        _target: &InstallTargetFiles,
        _classification: &crate::BaselineClassification,
    ) -> Result<()> {
        Ok(())
    }
    fn sign_and_verify(&self, staged_bundle: &Path, mode: MacosBundleSyncMode) -> Result<()>;
}

pub struct PlatformBundleSigner;
impl PreCommitBundleSigner for PlatformBundleSigner {
    fn requires_signing(&self) -> bool {
        cfg!(target_os = "macos")
    }
    fn applies_to(&self, bundle: &Path) -> Result<bool> {
        // Resource-only bundles have no app executable to ad-hoc sign.
        if !self.requires_signing() || !executable_bundle(bundle) {
            return Ok(false);
        }
        let bin = bundle.join("Contents/MacOS");
        reject_linked_members(bundle, &bin)?;
        if !bin.is_dir() {
            return Err(refused("macOS 应用包缺少可执行文件目录，已停止写入。"));
        }
        let seal = bundle.join("Contents/_CodeSignature/CodeResources");
        reject_linked_members(bundle, &seal)?;
        if !seal.is_file() {
            return Err(refused(
                "existing resource seal required for byte-identical bundle restore",
            ));
        }
        Ok(true)
    }
    fn verify_source(
        &self,
        target: &InstallTargetFiles,
        classification: &crate::BaselineClassification,
    ) -> Result<()> {
        preflight_macos_bundle_write(target)?;
        validate_signature_source(classification)
    }
    fn sign_and_verify(&self, bundle: &Path, mode: MacosBundleSyncMode) -> Result<()> {
        #[cfg(target_os = "macos")]
        {
            // Last check on the exact candidate before signing any nested code.
            policy::check_bundle(bundle).map_err(refused)?;
            fn codesign(bundle: &Path, args: &[&str]) -> Result<tx_engine::ProcessCaptureOutput> {
                let mut cmd = std::process::Command::new("/usr/bin/codesign");
                tx_engine::run_command_captured(cmd.args(args).arg(bundle), &Default::default())
                    .map_err(|e| refused(e.to_string()))
            }
            let sign = |path: &Path| -> Result<()> {
                let result = codesign(
                    path,
                    &[
                        "--force",
                        "--sign",
                        "-",
                        "--preserve-metadata=entitlements,flags,runtime",
                    ],
                )?;
                if !result.success {
                    return Err(refused(result.stderr_text()));
                }
                Ok(())
            };
            if mode == MacosBundleSyncMode::PlistAndFramework {
                if let Some(framework) = crate::baseline::macos_framework(bundle)? {
                    if !codesign(&framework, &["--verify", "--strict"])?.success {
                        sign(&framework)?;
                    }
                }
            }
            sign(bundle)?;
            let verification = codesign(bundle, &["--verify", "--deep", "--strict"])?;
            if !verification.success {
                return Err(refused(verification.stderr_text()));
            }
            Ok(())
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (bundle, mode);
            Err(InstallStateError::SignatureFailed(
                "system signer requires macOS".into(),
            ))
        }
    }
}

#[derive(PartialEq, Eq)]
enum Member {
    Directory,
    Link(PathBuf),
    File(String, fs::Permissions),
}

fn refused(detail: impl Into<String>) -> InstallStateError {
    InstallStateError::SignatureFailed(detail.into())
}

// Never follow directory aliases. A relative link that resolves outside the source bundle
// would let a recursive signing tool write outside its private copy.
fn inventory(root: &Path, copy_to: Option<&Path>) -> Result<BTreeMap<PathBuf, Member>> {
    let mut entries = BTreeMap::new();
    let mut dirs = vec![PathBuf::new()];
    let canonical_root = root.canonicalize()?;
    if let Some(dst) = copy_to {
        fs::create_dir(dst)?;
    }
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(root.join(&dir))? {
            let entry = entry?;
            let relative = dir.join(entry.file_name());
            let member = entry.path();
            let kind = entry.file_type()?;
            let dest = copy_to.map(|p| p.join(&relative));
            let value = if asar_core::parser::is_link(&fs::symlink_metadata(&member)?) {
                let link = fs::read_link(&member)?;
                if link.is_absolute() || !member.canonicalize()?.starts_with(&canonical_root) {
                    return Err(InstallStateError::UnsafePath(member.display().to_string()));
                }
                if let Some(dest) = dest {
                    #[cfg(unix)]
                    std::os::unix::fs::symlink(&link, dest)?;
                    #[cfg(not(unix))]
                    {
                        let _ = dest;
                        return Err(refused("unable to stage bundle links on this platform"));
                    }
                }
                Member::Link(link)
            } else if kind.is_dir() {
                if let Some(dest) = dest {
                    fs::create_dir(dest)?;
                }
                dirs.push(relative.clone());
                Member::Directory
            } else if kind.is_file() {
                let hash = if let Some(dest) = dest {
                    let hash = tx_engine::copy_synced_with_hash(&member, &dest)?;
                    fs::set_permissions(&dest, fs::metadata(&member)?.permissions())?;
                    hash
                } else {
                    file_sha256_hex(&member)?
                };
                Member::File(hash, fs::metadata(&member)?.permissions())
            } else {
                return Err(refused(format!(
                    "unsupported bundle member {}",
                    member.display()
                )));
            };
            entries.insert(relative, value);
        }
    }
    Ok(entries)
}

pub(crate) fn role_for(relative: &str) -> String {
    format!("sign-{}", sha256_hex(relative.as_bytes()))
}
pub(crate) fn matches_signing_role(role: &str, relative: &str) -> bool {
    role.starts_with("sign-") && relative.starts_with("Contents/") && role == role_for(relative)
}

/// Validate the physical ASAR's containing application even for legacy callers that
/// supplied only a Resources subdirectory or explicitly disabled metadata synchronization.
pub(crate) fn signing_required(
    target: &InstallTargetFiles,
    mode: MacosBundleSyncMode,
    signer: &dyn PreCommitBundleSigner,
) -> Result<bool> {
    if !signer.requires_signing() {
        return Ok(false);
    }
    let physical = target.primary_asar.canonicalize()?;
    let Some(bundle) = physical.ancestors().find(|p| {
        p.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
    }) else {
        return Ok(false);
    };
    if !signer.applies_to(bundle)? {
        return Ok(false);
    }
    if bundle != target.install_root.canonicalize()? || mode == MacosBundleSyncMode::Disabled {
        return Err(refused(
            "signing requires a bundle-aware operation with the full .app as its installation root",
        ));
    }
    Ok(true)
}

pub(crate) struct BundleCandidates<'a> {
    pub writes: &'a mut Vec<StagedFileWrite>,
    pub backup: &'a mut BackupSetManifest,
    pub sources: &'a mut BTreeMap<String, Option<String>>,
    pub outputs: &'a mut BTreeMap<String, String>,
    pub headers: &'a BTreeMap<String, String>,
    pub mode: MacosBundleSyncMode,
}

pub(crate) fn prepare_signed_bundle(
    lock: &TargetLockGuard,
    target: &InstallTargetFiles,
    scratch: &Path,
    signer: &dyn PreCommitBundleSigner,
    candidates: BundleCandidates<'_>,
) -> Result<()> {
    let root = &target.install_root;
    let BundleCandidates {
        writes,
        backup,
        sources,
        outputs,
        headers,
        mode,
    } = candidates;
    let staged = scratch.join("Candidate.app");
    if scratch.canonicalize()?.starts_with(root.canonicalize()?) {
        return Err(InstallStateError::UnsafePath(scratch.display().to_string()));
    }
    let originals = inventory(root, Some(&staged))?;
    let mut candidates = BTreeMap::new();
    let mut before_signing = BTreeMap::new();
    for (index, write) in writes.iter().enumerate() {
        let relative = write
            .target_path
            .strip_prefix(root)
            .map_err(|_| refused("bundle write lies outside staged root"))?;
        let staged_file = staged.join(relative);
        if !matches!(originals.get(relative), Some(Member::File(_, _))) {
            return Err(refused("bundle write does not name a regular member"));
        }
        let mode = fs::metadata(&staged_file)?.permissions();
        fs::remove_file(&staged_file)?;
        let hash = match &write.payload {
            Some(StagedPayload::Bytes(bytes)) => {
                tx_engine::write_synced_bytes(&staged_file, bytes)?;
                sha256_hex(bytes)
            }
            Some(StagedPayload::TempFile(file)) => {
                tx_engine::copy_synced_with_hash(file, &staged_file)?
            }
            None => {
                return Err(refused(
                    "cannot remove a bundle member while preparing a signature",
                ))
            }
        };
        fs::set_permissions(&staged_file, mode)?;
        before_signing.insert(relative.to_owned(), hash);
        candidates.insert(relative.to_owned(), index);
    }
    let physical_stage = staged.canonicalize()?;
    for (rel, member) in &originals {
        if matches!(member, Member::Link(_))
            && !staged
                .join(rel)
                .canonicalize()?
                .starts_with(&physical_stage)
        {
            return Err(InstallStateError::UnsafePath(rel.display().to_string()));
        }
    }
    signer.sign_and_verify(&staged, mode)?;
    let final_tree = inventory(&staged, None)?;
    if originals.keys().ne(final_tree.keys()) {
        return Err(refused("signer changed bundle layout; byte-identical restore requires existing signature members"));
    }
    let project = |p: &Path| {
        p.strip_prefix(root)
            .map(|r| staged.join(r))
            .map_err(|_| refused("invalid bundle target layout"))
    };
    let signed_target = InstallTargetFiles {
        install_root: staged.clone(),
        primary_asar: project(&target.primary_asar)?,
        secondary_asar: target.secondary_asar.as_deref().map(project).transpose()?,
        exe_path: target.exe_path.as_deref().map(project).transpose()?,
        ..target.clone()
    };
    crate::verify_macos_bundle_sync_compatible(&signed_target, headers, mode)?;
    let mut new_members = Vec::new();
    for (rel, original) in &originals {
        let final_member = &final_tree[rel];
        let (Member::File(before, before_mode), Member::File(after, after_mode)) =
            (original, final_member)
        else {
            if final_member != original {
                return Err(refused("signer changed directory or link topology"));
            }
            continue;
        };
        if before_mode != after_mode {
            return Err(refused("signer changed a bundle member permission mode"));
        }
        let live = root.join(rel);
        if let Some(&index) = candidates.get(rel) {
            let write = &mut writes[index];
            if matches!(
                write.role.as_str(),
                "primary_asar" | "secondary_asar" | "info_plist"
            ) && before_signing[rel] != *after
            {
                return Err(refused(format!(
                    "signer changed synchronized {}",
                    write.role
                )));
            }
            write.payload = Some(StagedPayload::TempFile(staged.join(rel)));
            outputs.insert(write.role.clone(), after.clone());
        } else {
            let relative = rel
                .to_str()
                .ok_or_else(|| refused("non-UTF-8 bundle member path"))?
                .replace('\\', "/");
            let role = role_for(&relative);
            let tracked = backup.files.iter().find(|e| e.role == role);
            if tracked.is_none() && before == after {
                continue;
            }
            if !matches_signing_role(&role, &relative) {
                return Err(refused("signature change is outside Contents"));
            }
            if before != after && !signature_member(&live, &relative)? {
                return Err(refused(format!(
                    "signer modified an unrelated bundle member: {relative}"
                )));
            }
            if mode == MacosBundleSyncMode::PlistOnly
                && before != after
                && relative.starts_with("Contents/Frameworks/")
            {
                return Err(refused(
                    "plist-only operation cannot replace framework code or signatures",
                ));
            }
            lock.validate_target(&live)?;
            if let Some(expected) = sources.get(&role) {
                if expected.as_ref() != Some(before) {
                    return Err(InstallStateError::RecoveryBlockedExternalChange(
                        live.display().to_string(),
                    ));
                }
            }
            sources.insert(role.clone(), Some(before.clone()));
            outputs.insert(role.clone(), after.clone());
            if before != after {
                if tracked.is_none() {
                    new_members.push(BackupFileEntry {
                        role: role.clone(),
                        relative_path: relative,
                        original_sha256: before.clone(),
                        original_header_sha256: None,
                        stored_filename: format!("{role}.bak"),
                    });
                }
                writes.push(StagedFileWrite {
                    role,
                    target_path: live,
                    payload: Some(StagedPayload::TempFile(staged.join(rel))),
                });
            }
        }
    }
    if inventory(root, None)? != originals {
        return Err(InstallStateError::RecoveryBlockedExternalChange(
            "application bundle changed during signing".into(),
        ));
    }
    backup::publish_expansion(lock, root, backup, new_members)?;
    Ok(())
}

fn signature_member(live: &Path, relative: &str) -> Result<bool> {
    if relative.ends_with("/_CodeSignature/CodeResources") {
        return Ok(true);
    }
    Ok(has_macho_magic(live)?)
}

/// Recognize a Mach-O header prefix only. This does not verify a code signature.
pub fn has_macho_magic(live: &Path) -> std::io::Result<bool> {
    use std::io::Read;
    let mut magic = [0; 4];
    if fs::File::open(live)?.read(&mut magic)? != 4 {
        return Ok(false);
    }
    // Mach-O thin and universal binaries, in either byte order.
    Ok(matches!(
        u32::from_be_bytes(magic),
        0xfeedface
            | 0xcefaedfe
            | 0xfeedfacf
            | 0xcffaedfe
            | 0xcafebabe
            | 0xbebafeca
            | 0xcafebabf
            | 0xbfbafeca
    ))
}
