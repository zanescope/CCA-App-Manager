//! Read-only checks of declared artifact metadata. Never launch installers.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use installer::manifest::CatalogPackageMetadata;
use installer::CatalogAppEntry;

use crate::store_upgrade::matches_package_architecture;
use crate::{ErrorCode, WorkbenchError};

fn mismatch() -> WorkbenchError {
    WorkbenchError::new(
        ErrorCode::IntegrityMismatch,
        "安装包实际格式、应用身份、架构或版本与目录声明不符，已停止导出。",
    )
}

/// The ZIP reader verifies the selected entry while the ASAR parser drains
/// its pipe. No temporary files or materialization of the payload are needed.
pub(crate) fn zip_application_version(path: &Path) -> Result<Option<String>, WorkbenchError> {
    std::thread::scope(|scope| {
        let (reader, mut writer) = std::io::pipe()?;
        let task = std::thread::Builder::new()
            .name("zip-release".into())
            .spawn_scoped(scope, move || {
                asar_core::parser::read_streamed_package_version(reader)
            })?;
        let found = installer::archive::stream_desktop_zip_asar(path, &mut writer);
        drop(writer);
        let release = task.join().map_err(|_| mismatch())?;
        if !found.map_err(|_| mismatch())? {
            return Ok(None);
        }
        let release = release.map_err(|_| mismatch())?;
        if release.len() > 128 || installer::compare_dotted_versions(&release, &release).is_none() {
            return Err(mismatch());
        }
        Ok(Some(release))
    })
}

/// Header probes identify containers only. In particular, a PE bootstrapper
/// can have a different machine type and version from the client it installs.
fn native_header(path: &Path, format: &str, platform: &str) -> std::io::Result<bool> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let mut head = [0u8; 100];
    file.read_exact(&mut head)?;
    Ok(match format {
        "exe" if head.starts_with(b"MZ") => {
            let offset = u64::from(u32::from_le_bytes(head[60..64].try_into().unwrap()));
            if !(64..=len - 24).contains(&offset) {
                return Ok(false);
            }
            file.seek(SeekFrom::Start(offset))?;
            let mut pe = [0u8; 24];
            file.read_exact(&mut pe)?;
            pe.starts_with(b"PE\0\0")
        }
        "msi" => {
            len >= 512
                && head.starts_with(b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1")
                && head[28..30] == [0xfe, 0xff]
                && matches!(u16::from_le_bytes([head[30], head[31]]), 9 | 12)
        }
        "pkg" => {
            let header = u64::from(u16::from_be_bytes([head[4], head[5]]));
            let toc = u64::from_be_bytes(head[8..16].try_into().unwrap());
            head.starts_with(b"xar!")
                && header >= 28
                && toc > 0
                && header.checked_add(toc).is_some_and(|end| end <= len)
        }
        "dmg" if len >= 512 => {
            file.seek(SeekFrom::End(-512))?;
            let mut trailer = [0u8; 4];
            file.read_exact(&mut trailer)?;
            trailer == *b"koly"
        }
        "deb" => {
            head.starts_with(b"!<arch>\ndebian-binary")
                && matches!(head[21], b' ' | b'/')
                && &head[66..72] == b"\x60\n2.0\n"
        }
        "rpm" => head.starts_with(b"\xed\xab\xee\xdb") && head[96..99] == [0x8e, 0xad, 0xe8],
        "appimage" if matches!(&head[8..11], b"AI\x01" | b"AI\x02") => matches!(
            (platform, binary_inspect::runtime_image(&mut file)?),
            ("linux-x64", binary_inspect::Image::LinuxX64)
                | ("linux-arm64", binary_inspect::Image::LinuxArm64)
        ),
        _ => false,
    })
}

fn check_store(
    path: &Path,
    entry: &CatalogAppEntry,
    meta: &CatalogPackageMetadata,
    bundle: bool,
) -> Result<(), WorkbenchError> {
    let (name, version, arch_ok) = if bundle {
        let id = installer::archive::inspect_appx_bundle_identity(path).map_err(|_| mismatch())?;
        let ok = id.architectures.iter().any(|arch| {
            arch.eq_ignore_ascii_case("neutral")
                || matches_package_architecture(Some(arch), &entry.platform)
        });
        (id.name, id.version, ok)
    } else {
        let id = installer::inspect_msix_manifest_identity(path).map_err(|_| mismatch())?;
        let ok = matches_package_architecture(id.architecture.as_deref(), &entry.platform);
        (id.name, id.version, ok)
    };
    let expected = match crate::installer_trust::desktop_client(&entry.id.to_ascii_lowercase()) {
        Some("claude") => Some("Claude"),
        Some("codex") => Some("OpenAI.Codex"),
        _ => None,
    };
    if !arch_ok
        || expected.is_some_and(|id| !name.eq_ignore_ascii_case(id))
        || version.split('.').count() != 4
        || version
            .split('.')
            .any(|part| !part.bytes().all(|b| b.is_ascii_digit()) || part.parse::<u16>().is_err())
        || meta.package_version.as_ref().is_some_and(|v| v != &version)
    {
        return Err(mismatch());
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct Inspection {
    pub codex_msix_candidate: bool,
    pub msix_package_version: Option<String>,
    pub msix_app_version: Option<String>,
    pub zip_release: Option<String>,
}

/// A v1 row without metadata keeps its existing Codex probe and otherwise
/// only asserts the SHA and size. A declared ZIP must never be interpreted
/// as a Store package just because it carried a leftover AppxManifest.xml.
pub(super) fn inspect(
    path: &Path,
    entry: &CatalogAppEntry,
    declared: Option<&CatalogPackageMetadata>,
    legacy_msix_candidate: bool,
) -> Result<Inspection, WorkbenchError> {
    let format = declared.and_then(|meta| meta.package_format.as_deref());
    let is_codex = entry.platform.starts_with("windows-")
        && crate::installer_trust::desktop_client(&entry.id.to_ascii_lowercase()) == Some("codex");
    if is_codex && format.map_or(legacy_msix_candidate, |f| f == "msix") {
        let package = crate::store_upgrade::checked_package_version(path, &entry.platform)?;
        let app = package
            .as_ref()
            .and_then(|_| crate::store_upgrade::archived_codex_app_version(path));
        super::check_package_metadata(declared, package.as_deref(), app.as_deref())?;
        return Ok(Inspection {
            codex_msix_candidate: true,
            msix_package_version: package,
            msix_app_version: app,
            zip_release: None,
        });
    }
    let mut result = Inspection::default();
    let (Some(meta), Some(format)) = (declared, format) else {
        return Ok(result);
    };
    tx_engine::checked_path(path)?;
    match format {
        "msixbundle" | "appxbundle" => check_store(path, entry, meta, true)?,
        "msix" | "appx" | "zip" => {
            if format != "zip" {
                check_store(path, entry, meta, false)?;
            }
            let release = zip_application_version(path)?;
            // Ordering equivalence cannot establish the exact release label.
            if matches!((&meta.app_version, &release), (Some(expected), Some(actual)) if expected != actual)
            {
                return Err(mismatch());
            }
            result.zip_release = release;
        }
        _ if !native_header(path, format, &entry.platform).map_err(|_| mismatch())? => {
            return Err(mismatch());
        }
        _ => {}
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use crate::{audit_store::AuditStore, path_guard::PathGuard, SharedStateRoot};

    async fn verify_both(
        bytes: &[u8],
        id: &str,
        platform: &str,
        format: &str,
        package: Option<&str>,
        valid: bool,
    ) {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().join("state");
        let cache = state.join("downloads");
        fs::create_dir_all(&cache).unwrap();
        let digest = tx_engine::sha256_hex(bytes);
        fs::write(cache.join(format!("{digest}.verified")), bytes).unwrap();
        let mut item = serde_json::json!({
            "id":id,"kind":"desktop","version":"2.1.0","appVersion":"2.1.0",
            "platform":platform,"installerKind":if format=="zip" {"portable-zip"} else {"native-installer"},
            "packageFormat":format,"sizeBytes":bytes.len(),"sha256":digest,
            "sources":[{"kind":"mirror","url":format!("https://mirror.example.invalid/application.{format}")}]
        });
        if let Some(value) = package {
            item["packageVersion"] = value.into();
        }
        let raw = serde_json::json!({"schemaVersion":1,"publishedAt":"2026-12-28","apps":[item]})
            .to_string();
        let pin = tx_engine::sha256_hex(raw.as_bytes());
        let manager = OperationCoordinator::new(
            SharedStateRoot::with_base_dir(state),
            PathGuard::empty(),
            AuditStore::open(temp.path().join("audit.jsonl")),
            crate::default_flavor_id(),
        );
        let output = temp.path().join("export");
        let direct = manager
            .download_catalog_artifact(&raw, &pin, id, "2.1.0", platform)
            .await;
        let exported = manager
            .download_and_stage_catalog_artifact(
                &raw,
                &pin,
                id,
                "2.1.0",
                platform,
                None,
                None,
                Some(&output),
            )
            .await;
        if valid {
            assert_eq!(fs::read(direct.unwrap()).unwrap(), bytes);
            let result = exported.unwrap();
            assert!(result
                .file_name
                .to_ascii_lowercase()
                .ends_with(&format!(".{format}")));
            assert_eq!(fs::read(result.exported_path.unwrap()).unwrap(), bytes);
        } else {
            assert_eq!(
                direct.unwrap_err().code,
                ErrorCode::IntegrityMismatch,
                "{format}"
            );
            assert_eq!(
                exported.unwrap_err().code,
                ErrorCode::IntegrityMismatch,
                "{format}"
            );
            assert!(!output.exists());
        }
    }

    #[tokio::test]
    async fn digest_matching_foreign_formats_fail_before_export_on_all_platforms() {
        for (platform, format) in [
            ("windows-x64", "exe"),
            ("windows-x64", "msi"),
            ("windows-x64", "msix"),
            ("windows-x64", "msixbundle"),
            ("windows-x64", "appx"),
            ("windows-x64", "appxbundle"),
            ("macos-arm64", "pkg"),
            ("macos-arm64", "dmg"),
            ("macos-arm64", "zip"),
            ("linux-x64", "deb"),
            ("linux-x64", "rpm"),
            ("linux-arm64", "appimage"),
        ] {
            verify_both(
                b"<html>not an installer</html>",
                "claude-desktop",
                platform,
                format,
                None,
                false,
            )
            .await;
        }
    }

    #[test]
    fn native_header_probes_accept_their_own_format_only() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("header");
        let formats = ["exe", "msi", "pkg", "dmg", "rpm", "deb", "appimage"];
        for kind in formats {
            let mut data = [0; 1024];
            match kind {
                "exe" => {
                    data[..2].copy_from_slice(b"MZ");
                    data[60] = 128;
                    data[128..132].copy_from_slice(b"PE\0\0");
                    data[132..134].copy_from_slice(&0x14cu16.to_le_bytes());
                }
                "msi" => {
                    data[..8].copy_from_slice(b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1");
                    data[28..32].copy_from_slice(&[0xfe, 0xff, 9, 0]);
                }
                "pkg" => {
                    data[..4].copy_from_slice(b"xar!");
                    data[5] = 28;
                    data[15] = 42;
                }
                "dmg" => data[512..516].copy_from_slice(b"koly"),
                "rpm" => {
                    data[..4].copy_from_slice(b"\xed\xab\xee\xdb");
                    data[96..99].copy_from_slice(&[0x8e, 0xad, 0xe8]);
                }
                "deb" => {
                    data[..22].copy_from_slice(b"!<arch>\ndebian-binary ");
                    data[66..72].copy_from_slice(b"\x60\n2.0\n");
                }
                "appimage" => {
                    data[..6].copy_from_slice(b"\x7fELF\x02\x01");
                    data[8..11].copy_from_slice(b"AI\x02");
                    data[18] = 62;
                }
                _ => unreachable!(),
            }
            fs::write(&file, data).unwrap();
            for probe in formats {
                assert_eq!(
                    super::native_header(&file, probe, "linux-x64").unwrap_or(false),
                    probe == kind,
                    "{kind} -> {probe}"
                );
            }
            if kind == "appimage" {
                assert!(!super::native_header(&file, kind, "linux-arm64").unwrap());
            }
        }
    }

    #[tokio::test]
    async fn bundle_checks_the_outer_identity_and_application_arch_not_resource_arch() {
        for (name, arch, valid) in [
            ("Claude", "x64", true),
            ("Claude", "arm64", false),
            ("Other", "x64", false),
        ] {
            let xml = format!(
                r#"<Bundle xmlns="http://schemas.microsoft.com/appx/2013/bundle"><Identity Name="{name}" Version="2.1.0.0"/><Packages><Package Type="application" Architecture="{arch}"/><Package Type="resource" Architecture="x64"/></Packages></Bundle>"#
            );
            let bytes = installer::build_zip_from_files(&std::collections::BTreeMap::from([(
                "AppxMetadata/AppxBundleManifest.xml".into(),
                xml.into_bytes(),
            )]))
            .unwrap();
            verify_both(
                &bytes,
                "claude-desktop",
                "windows-x64",
                "msixbundle",
                Some("2.1.0.0"),
                valid,
            )
            .await;
        }
    }

    #[tokio::test]
    async fn claude_msix_requires_matching_name_architecture_and_package_version() {
        for (name, arch, version, valid) in [
            ("Claude", "x64", "2.1.0.0", true),
            ("OpenAI.Codex", "x64", "2.1.0.0", false),
            ("Claude", "arm64", "2.1.0.0", false),
            ("Claude", "x64", "2.2.0.0", false),
        ] {
            let xml = format!(
                r#"<Package><Identity Name="{name}" Version="{version}" ProcessorArchitecture="{arch}" /></Package>"#
            );
            let bytes = installer::build_zip_from_files(&std::collections::BTreeMap::from([(
                "AppxManifest.xml".into(),
                xml.into_bytes(),
            )]))
            .unwrap();
            verify_both(
                &bytes,
                "claude-desktop",
                "windows-x64",
                "msix",
                Some("2.1.0.0"),
                valid,
            )
            .await;
        }
    }

    #[tokio::test]
    async fn electron_zip_checks_only_recognized_layouts_and_preserves_other_distribution_formats()
    {
        for (name, version, valid) in [
            ("resources/app.asar", "2.1.0", true),
            ("resources/app.asar", "2.1.0+hotfix", false),
            ("resources/app.asar", "2.1.0.0", false),
            ("resources/app.asar", "v2.1.0", false),
            ("app/resources/app.asar", "2.0.0", false),
            ("resources/app.asar", "2.0.0", false),
            ("tools/resources/app.asar", "2.0.0", true),
            ("Codex.app/Contents/Resources/app.asar", "2.0.0", false),
            (
                "tools/Claude.app/Contents/Resources/app.asar",
                "2.0.0",
                true,
            ),
        ] {
            let (asar, _) = asar_core::fixture::AsarFixtureBuilder::new()
                .with_package_version("codex-desktop", version)
                .build_bytes()
                .unwrap();
            let bytes = installer::build_zip_from_files(&std::collections::BTreeMap::from([
                (name.into(), asar),
                (
                    "AppxManifest.xml".into(),
                    br#"<Package><Identity Name="OpenAI.Codex" Version="1.2.3.4" /></Package>"#
                        .to_vec(),
                ),
            ]))
            .unwrap();
            verify_both(&bytes, "codex-desktop", "windows-x64", "zip", None, valid).await;
        }
    }
}
