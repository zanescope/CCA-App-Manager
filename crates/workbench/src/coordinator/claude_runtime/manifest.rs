//! Claude Desktop chooses its own compatible runtime. Never resolve "latest" or execute JS.
use super::{invalid, WorkbenchError};
use base64::{engine::general_purpose::STANDARD, Engine};
use ring::signature;
use serde::Deserialize;
use std::{collections::BTreeMap, path::Path};

pub(super) const BASE: &str = "https://downloads.claude.ai/claude-code-releases";
pub(super) const MANIFEST: &str = "manifest.zst.json";
pub(super) const SIGNATURE: &str = "manifest.zst.json.raw-sig.json";
pub(super) const META_LIMIT: usize = 128 * 1024;

#[derive(Deserialize)]
struct DesktopPin {
    version: String,
    manifest: Manifest,
    #[serde(rename = "baseUrl")]
    base_url: String,
}
#[derive(Deserialize)]
struct Manifest {
    version: String,
    #[serde(default)]
    commit: Option<String>,
    platforms: BTreeMap<String, Platform>,
}
#[derive(Deserialize)]
struct Platform {
    binary: Option<String>,
    #[serde(flatten)]
    file: Artifact,
    bundle: Option<Artifact>,
}
#[derive(Deserialize)]
struct Artifact {
    checksum: String,
    size: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Pin {
    pub version: String,
    pub platform: String,
    pub archive: &'static str,
    pub checksum: String,
    pub size: u64,
}

impl Pin {
    pub fn executable(&self) -> &'static str {
        match self.archive {
            "claude.app.tar.zst" => "claude.app/Contents/MacOS/claude",
            "claude.exe.zst" => "claude.exe",
            _ => "claude",
        }
    }
    pub fn folder(&self) -> String {
        format!("Claude-Code-{}-{}", self.version, self.platform)
    }
}

impl Manifest {
    fn select(&self, platform: &str) -> Result<Pin, WorkbenchError> {
        let version = &self.version;
        if version.len() > 48
            || version.split('.').count() != 3
            || !version
                .split('.')
                .all(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()))
        {
            return Err(invalid());
        }
        let entry = self.platforms.get(platform).ok_or_else(invalid)?;
        let (archive, file) = match (platform, &entry.bundle) {
            ("darwin-arm64" | "darwin-x64", Some(bundle)) => ("claude.app.tar.zst", bundle),
            ("win32-x64" | "win32-arm64", _) => ("claude.exe.zst", &entry.file),
            ("linux-x64" | "linux-arm64" | "darwin-x64" | "darwin-arm64", _) => {
                ("claude.zst", &entry.file)
            }
            _ => return Err(invalid()),
        };
        if (archive != "claude.app.tar.zst" && entry.binary.as_deref() != Some(archive))
            || !(1..=512 * 1024 * 1024).contains(&file.size)
            || !tx_engine::is_sha256_hex(&file.checksum)
        {
            return Err(invalid());
        }
        Ok(Pin {
            version: version.clone(),
            platform: platform.to_owned(),
            archive,
            checksum: file.checksum.to_ascii_lowercase(),
            size: file.size,
        })
    }
}

impl DesktopPin {
    // Some stable desktop installers embed a pre-promotion manifest. Only accept
    // a path tied to that build. Never use the embedded URL as a download source.
    fn known_release(&self) -> bool {
        self.version == self.manifest.version
            && (self.base_url == BASE
                || self
                    .base_url
                    .strip_prefix(BASE)
                    .and_then(|suffix| suffix.strip_prefix("/rc/"))
                    .is_some_and(|commit| {
                        commit.len() == 40
                            && commit.bytes().all(|c| c.is_ascii_hexdigit())
                            && self.manifest.commit.as_deref() == Some(commit)
                    }))
    }
}

// The bundler changes chunk names, symbols and key order between builds. Parse only bounded
// JSON values around the release URL. The independently signed manifest must agree before writes.
fn scan(text: &str, platform: &str, found: &mut Option<Pin>) -> Result<(), WorkbenchError> {
    for (i, _) in text.match_indices(BASE).take(64) {
        let start = text.floor_char_boundary(i.saturating_sub(META_LIMIT));
        for (offset, _) in text[start..i].rmatch_indices('{').take(64) {
            let bytes = &text.as_bytes()[start + offset..];
            let Some(Ok(data)) =
                serde_json::Deserializer::from_slice(&bytes[..bytes.len().min(META_LIMIT)])
                    .into_iter::<DesktopPin>()
                    .next()
            else {
                continue;
            };
            if !data.known_release() {
                return Err(invalid());
            }
            let pin = data.manifest.select(platform)?;
            if found.as_ref().is_some_and(|old| old != &pin) {
                return Err(WorkbenchError::precondition(
                    "Claude 内含多组冲突的运行组件版本，已停止自动安装。",
                ));
            }
            *found = Some(pin);
            break;
        }
    }
    Ok(())
}

pub(super) fn discover(path: &Path, platform: &str) -> Result<Pin, WorkbenchError> {
    let parsed = asar_core::open_header(path)?;
    let mut found = None;
    let mut budget = 160 * 1024 * 1024usize;
    for entry in parsed.entries() {
        let name = &entry.relative_path;
        if entry.is_symlink
            || entry.unpacked
            || !name.ends_with(".js") && !name.ends_with(".cjs") && !name.ends_with(".json")
            || name.starts_with("node_modules/")
            || entry.size > 32 * 1024 * 1024
        {
            continue;
        }
        budget = budget.checked_sub(entry.size).ok_or_else(invalid)?;
        let data = parsed.read_entry_bytes(name)?;
        if let Ok(text) = std::str::from_utf8(&data) {
            scan(text, platform, &mut found)?
        }
    }
    found.ok_or_else(|| {
        WorkbenchError::precondition(
            "未识别此 Claude 版本的运行组件清单，已保留客户端原有下载方式。",
        )
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Sidecar {
    schema: u32,
    algorithm: String,
    public_key_sha256: String,
    signature: String,
}

pub(super) fn authenticate(
    pin: &Pin,
    manifest: &[u8],
    signature: &[u8],
) -> Result<(), WorkbenchError> {
    let sidecar: Sidecar = serde_json::from_slice(signature).map_err(|_| invalid())?;
    // Anthropic claude-code-release-signing-key, PKCS#1 DER. Fingerprint is over SPKI.
    if sidecar.schema != 1
        || sidecar.algorithm != "RSASSA-PKCS1-v1_5-SHA512"
        || sidecar.public_key_sha256
            != "89a24e2e18d2f8fa4627a0a47cf76c3682aef237b60d2cd115d6f5202e2e9896"
    {
        return Err(invalid());
    }
    let key = STANDARD
        .decode(include_str!("release-key.b64").trim())
        .map_err(|_| invalid())?;
    let sig = STANDARD.decode(sidecar.signature).map_err(|_| invalid())?;
    let signed = [b"claude-code-manifest-v1\0".as_slice(), manifest].concat();
    signature::UnparsedPublicKey::new(&signature::RSA_PKCS1_2048_8192_SHA512, key)
        .verify(&signed, &sig)
        .map_err(|_| invalid())?;
    let verified: Manifest = serde_json::from_slice(manifest).map_err(|_| invalid())?;
    if verified.select(&pin.platform)? != *pin {
        return Err(invalid());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn promoted_build_requires_matching_commit_and_exact_origin() {
        let commit = "a0".repeat(20);
        let mut data = serde_json::json!({
            "version":"2.1.1", "baseUrl":format!("{BASE}/rc/{commit}"),
            "manifest":{"version":"2.1.1","commit":commit,"baseUrl":format!("{BASE}/rc/{commit}"),
                "platforms":{"linux-x64":{"size":100,"binary":"claude.zst","checksum":"ab".repeat(32)}}}
        });
        let mut pin = None;
        scan(&data.to_string(), "linux-x64", &mut pin).unwrap();
        assert_eq!(pin.unwrap().version, "2.1.1");
        for suffix in ["../x".to_string(), "bc".repeat(20), format!("{commit}?x")] {
            data["baseUrl"] = format!("{BASE}/rc/{suffix}").into();
            assert!(scan(&data.to_string(), "linux-x64", &mut None).is_err());
        }
    }

    #[test]
    fn pin_tracks_renamed_future_bundles_and_rejects_ambiguity() {
        let format = |v: &str| {
            serde_json::json!({
            "manifest":{"platforms":{"win32-arm64":{"size":100,"binary":"claude.exe.zst","checksum":"ab".repeat(32)}},"version":v},
            "baseUrl":BASE, "version":v, "newField":true
        }).to_string()
        };
        let mut got = None;
        scan(
            &format!("let newName=JSON.parse('{}')", format("20.43.1902")),
            "win32-arm64",
            &mut got,
        )
        .unwrap();
        assert_eq!(got.as_ref().unwrap().version, "20.43.1902");
        assert!(scan(&format("20.43.1903"), "win32-arm64", &mut got).is_err());
        assert!(scan(&format("../2.0.0"), "win32-arm64", &mut None).is_err());
        assert!(scan(&format("3.0.0"), "win32-x64", &mut None).is_err());
    }
}
