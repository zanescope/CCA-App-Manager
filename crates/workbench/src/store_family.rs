//! Resolve installed Store identities through the same pin and registered
//! physical root used by the portable publisher. Never enumerate user data.

use crate::WorkbenchError;
use electron_state::WindowsStorePackageProbe;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Registration {
    pub(crate) family: String,
    pub(crate) version: String,
    pub(crate) root: PathBuf,
}

fn invalid() -> WorkbenchError {
    WorkbenchError::precondition("无法核对商店包的安装位置、发布者或包系列名称。")
}

fn project(
    root: &Path,
    name: &str,
    verified: WindowsStorePackageProbe,
) -> Result<Registration, WorkbenchError> {
    let family = verified.package_family_name.ok_or_else(invalid)?;
    let version = verified.package_version.ok_or_else(invalid)?;
    let (package, publisher) = family.split_once('_').ok_or_else(invalid)?;
    if !package.eq_ignore_ascii_case(name)
        || !verified
            .package_name
            .is_some_and(|s| s.eq_ignore_ascii_case(name))
        || publisher.len() != 13
        || !publisher.bytes().all(|b| b.is_ascii_alphanumeric())
        || version.split('.').count() != 4
        || !version
            .split('.')
            .all(|s| s.bytes().all(|b| b.is_ascii_digit()) && s.parse::<u16>().is_ok())
    {
        return Err(invalid());
    }
    Ok(Registration {
        family,
        version,
        root: root.to_owned(),
    })
}

#[cfg(windows)]
mod windows {
    use super::*;
    use electron_state::{PlatformSignatureVerifier, SignatureVerifier};
    use std::{
        os::windows::fs::MetadataExt,
        sync::Mutex,
        time::{Duration, Instant},
    };

    // Short-lived positive projections only. The transaction and package
    // publisher still perform their normal full verification before writes.
    struct Observation {
        at: Instant,
        registration: Registration,
        files: Vec<(u64, u64, u64)>,
    }
    static CLAUDE: Mutex<Option<Observation>> = Mutex::new(None);
    static CODEX: Mutex<Option<Observation>> = Mutex::new(None);

    /// A post-commit cache cleanup cannot call the OS verifier under the
    /// installation lock. Reuse only an unexpired, unchanged positive result.
    pub(crate) fn cached_family(client: &str, root: &Path) -> Option<String> {
        let cache = match client {
            "claude" => &CLAUDE,
            "codex" => &CODEX,
            _ => return None,
        };
        let root = tx_engine::checked_path(root).ok()?;
        let files = fingerprint(&root).ok()?;
        let observation = cache.lock().ok()?;
        observation
            .as_ref()
            .filter(|c| {
                c.registration.root == root
                    && c.at.elapsed() < Duration::from_secs(30)
                    && c.files == files
            })
            .map(|c| c.registration.family.clone())
    }

    fn fingerprint(root: &Path) -> Result<Vec<(u64, u64, u64)>, WorkbenchError> {
        [
            "",
            "AppxManifest.xml",
            "AppxBlockMap.xml",
            "AppxSignature.p7x",
            "AppxMetadata/CodeIntegrity.cat",
        ]
        .iter()
        .map(|rel| {
            let path = tx_engine::checked_path(&root.join(rel))?;
            match std::fs::metadata(path) {
                Ok(m) => Ok((m.creation_time(), m.last_write_time(), m.file_size())),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound && rel.ends_with(".cat") => {
                    Ok((0, 0, 0))
                }
                Err(err) => Err(err.into()),
            }
        })
        .collect()
    }

    fn verified(
        verifier: &PlatformSignatureVerifier,
        cache: &Mutex<Option<Observation>>,
        name: &str,
        root: &Path,
    ) -> Result<Registration, WorkbenchError> {
        let root = tx_engine::checked_path(root)?;
        let files = fingerprint(&root)?;
        if let Some(cached) = cache.lock().map_err(|_| invalid())?.as_ref().filter(|c| {
            c.registration.root == root
                && c.at.elapsed() < Duration::from_secs(30)
                && c.files == files
        }) {
            return Ok(cached.registration.clone());
        }
        // Never hold the cache mutex while calling the OS signature verifier.
        let probe = verifier
            .verified_store_registration(&root, name)?
            .ok_or_else(invalid)?;
        let registration = project(&root, name, probe)?;
        if fingerprint(&root)? != files {
            return Err(invalid());
        }
        *cache.lock().map_err(|_| invalid())? = Some(Observation {
            at: Instant::now(),
            registration: registration.clone(),
            files,
        });
        Ok(registration)
    }

    pub(crate) fn claude_family(selected: Option<&Path>) -> Result<Option<String>, WorkbenchError> {
        let verifier = PlatformSignatureVerifier::for_anthropic_claude();
        if let Some(root) = selected {
            return Ok(Some(verified(&verifier, &CLAUDE, "Claude", root)?.family));
        }
        let mut family = None;
        for root in verifier.discover_store_package_roots("Claude") {
            let found = verified(&verifier, &CLAUDE, "Claude", &root)?.family;
            if family.as_ref().is_some_and(|previous| previous != &found) {
                return Err(WorkbenchError::precondition(
                    "检测到多个 Claude 商店包，请先选择安装位置。",
                ));
            }
            family = Some(found);
        }
        Ok(family)
    }

    pub(crate) fn codex(root: &Path) -> Result<Registration, WorkbenchError> {
        verified(
            &PlatformSignatureVerifier::for_openai_codex(),
            &CODEX,
            "OpenAI.Codex",
            root,
        )
    }
}

#[cfg(windows)]
pub(crate) use windows::{cached_family, claude_family, codex};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn family_names_are_dynamic_and_never_path_components_from_another_package() {
        let root = Path::new("registered-source");
        for name in ["Claude", "OpenAI.Codex"] {
            let family = format!("{name}_abc1234xyz987");
            let probe = WindowsStorePackageProbe {
                package_name: Some(name.into()),
                package_family_name: Some(family.clone()),
                package_version: Some("12.3.4.5".into()),
                ..Default::default()
            };
            let registration = project(root, name, probe.clone()).unwrap();
            assert_eq!(registration.root, root);
            assert_eq!(registration.family, family);
            for family in [
                "Other_abc1234xyz987",
                "Claude_../wrong",
                "Claude_",
                "OpenAI.CodexPrimaryRuntime_abc1234xyz987",
            ] {
                let mut bad = probe.clone();
                bad.package_family_name = Some(family.into());
                assert!(project(root, name, bad).is_err());
            }
        }
    }
}
