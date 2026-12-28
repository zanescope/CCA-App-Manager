//! macOS signs some native modules after Electron records their pre-sign sizes.
//! Bind both the ASAR and its unpacked Mach-O files to the same original seal.
use super::*;
use std::io::{Cursor, Read};
use tx_engine::hash::Sha256Hasher;

use super::CODE_RESOURCES as SEAL;
const ARCHIVE: &str = "Resources/app.asar";

/// Called only after a successful live official bundle signature check.
/// A seal preserved in an older backup cannot attest to new bytes.
pub(super) fn archives_match(
    target: &InstallTargetFiles,
    hashes: &BTreeMap<String, String>,
) -> bool {
    let Some(files) = fs::read(target.install_root.join(SEAL))
        .ok()
        .and_then(|bytes| plist::Value::from_reader(Cursor::new(bytes)).ok())
        .and_then(|mut value| {
            value
                .as_dictionary_mut()?
                .remove("files2")?
                .into_dictionary()
        })
    else {
        return false;
    };
    let contents = target.install_root.join("Contents");
    [
        ("primary_asar", Some(&target.primary_asar)),
        ("secondary_asar", target.secondary_asar.as_ref()),
    ]
    .into_iter()
    .all(|(role, path)| {
        let Some(path) = path else {
            return true;
        };
        let Ok(key) = relative_posix(&contents, path) else {
            return false;
        };
        let Some(bytes) = files
            .get(&key)
            .and_then(plist::Value::as_dictionary)
            .and_then(|row| row.get("hash2"))
            .and_then(plist::Value::as_data)
        else {
            return false;
        };
        hashes.get(role).is_some_and(|expected| {
            bytes.iter().map(|b| format!("{b:02x}")).collect::<String>() == *expected
        })
    })
}

pub(super) struct Seal {
    contents: PathBuf,
    files: plist::Dictionary,
}

impl Seal {
    pub(super) fn load(
        target: &InstallTargetFiles,
        status: &CodeSignatureStatus,
        current_sha: &str,
        backup: Option<&BackupSetManifest>,
        backups_dir: &Path,
    ) -> Option<Self> {
        let root = &target.install_root;
        let contents = root.join("Contents");
        if !crate::bundle_signing::executable_bundle(root)
            || target.primary_asar != contents.join(ARCHIVE)
        {
            return None;
        }
        reject_linked_members(root, &target.primary_asar).ok()?;
        let (bytes, original_sha) =
            if matches!(status, CodeSignatureStatus::VerifiedOfficial { .. }) {
                let seal = root.join(SEAL);
                reject_linked_members(root, &seal).ok()?;
                (fs::read(seal).ok()?, current_sha)
            } else {
                // Never trust a new ad-hoc seal. Use the saved original only for
                // this installation's recorded ASAR. Classification also checks
                // the complete unpacked tree and all original/patched hashes.
                let b = backup?;
                if b.baseline_provenance != BaselineProvenance::VerifiedOfficialBaseline
                    || b.app != target.app
                    || b.root_id != tx_engine::canonical_install_root_id(root).ok()?.1
                {
                    return None;
                }
                let archive = b.files.iter().find(|f| f.role == "primary_asar")?;
                if current_sha != archive.original_sha256
                    && !b
                        .last_patched_files
                        .get("primary_asar")
                        .is_some_and(|s| s == current_sha)
                {
                    return None;
                }
                let file = b.files.iter().find(|f| {
                    f.relative_path == SEAL
                        && crate::bundle_signing::matches_signing_role(&f.role, SEAL)
                })?;
                let path =
                    backup_stored_file_path(backups_dir, &b.backup_id, &file.stored_filename);
                reject_linked_members(backups_dir, &path).ok()?;
                let bytes = fs::read(path).ok()?;
                if sha256_hex(&bytes) != file.original_sha256 {
                    return None;
                }
                (bytes, archive.original_sha256.as_str())
            };
        let mut plist = plist::Value::from_reader(Cursor::new(bytes)).ok()?;
        let files = plist
            .as_dictionary_mut()?
            .remove("files2")?
            .into_dictionary()?;
        let seal = Self {
            contents: fs::canonicalize(contents).ok()?,
            files,
        };
        let hash = seal.hash(ARCHIVE)?;
        (hash
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
            == original_sha)
            .then_some(seal)
    }

    fn hash(&self, key: &str) -> Option<&[u8]> {
        self.files
            .get(key)?
            .as_dictionary()?
            .get("hash2")?
            .as_data()
    }

    pub(super) fn matches_native(&self, path: &Path) -> bool {
        let Some(key) = path
            .strip_prefix(&self.contents)
            .ok()
            .and_then(Path::to_str)
        else {
            return false;
        };
        if !key.starts_with("Resources/app.asar.unpacked/") {
            return false;
        }
        let Some(expected) = self.hash(key) else {
            return false;
        };
        let Ok(mut file) = fs::File::open(path) else {
            return false;
        };
        let mut magic = [0; 4];
        if file.read_exact(&mut magic).is_err()
            || !matches!(
                u32::from_be_bytes(magic),
                0xcffaedfe | 0xcafebabe | 0xcafebabf
            )
        {
            return false;
        }
        let mut hash = Sha256Hasher::default();
        hash.update(&magic);
        let mut block = [0; 65536];
        loop {
            match file.read(&mut block) {
                Ok(0) => return hash.finish_bytes() == expected,
                Ok(n) => hash.update(&block[..n]),
                Err(_) => return false,
            }
        }
    }
}
