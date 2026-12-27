//! Read public routing fields on explicit request. Never resolve credentials or
//! evaluate helpers. The caller applies the edition policy before showing candidates.
use crate::{Client, ProviderProfile};
use serde::{de::DeserializeOwned, Deserialize};
use std::{
    fs,
    io::{self, ErrorKind, Read},
    path::{Component, Path},
};
use zeroize::Zeroizing;

const MAX_BYTES: usize = 1024 * 1024;
const MAX_CARDS: usize = 32;

/// Only the coordinator selects a client home. No renderer-supplied file names.
pub fn local_profiles(home: &Path, client: Client) -> io::Result<Vec<ProviderProfile>> {
    if !home.is_absolute() || home.components().any(|c| c == Component::ParentDir) {
        return Err(ErrorKind::InvalidInput.into());
    }
    for dir in home.ancestors().collect::<Vec<_>>().into_iter().rev() {
        if !directory(dir)? {
            return Ok(Vec::new());
        }
    }
    let candidate = match client {
        Client::ClaudeDesktop => return desktop_profiles(&home.join("configLibrary")),
        Client::ClaudeCode => {
            json::<CodeSettings>(&home.join("settings.json"))?.and_then(CodeSettings::profile)
        }
        Client::Antigravity => {
            json::<Antigravity>(&home.join("config.json"))?.and_then(Antigravity::profile)
        }
        Client::Codex => read_config(&home.join("config.toml"))?
            .as_deref()
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
            .and_then(codex_profile),
    };
    Ok(candidate.into_iter().collect())
}

fn directory(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() && !fs_guard::metadata_is_link(&meta) => Ok(true),
        Ok(_) => Err(ErrorKind::PermissionDenied.into()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

fn read_config(path: &Path) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if !meta.is_file() || fs_guard::metadata_is_link(&meta) {
        return Err(ErrorKind::PermissionDenied.into());
    }
    if meta.len() > MAX_BYTES as u64 {
        return Err(ErrorKind::InvalidData.into());
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let file = options.open(path)?;
    let opened = file.metadata()?;
    if !opened.is_file() || fs_guard::metadata_is_link(&opened) {
        return Err(ErrorKind::PermissionDenied.into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if opened.dev() != meta.dev() || opened.ino() != meta.ino() || opened.nlink() != 1 {
            return Err(ErrorKind::PermissionDenied.into());
        }
    }
    let mut bytes = Zeroizing::new(Vec::with_capacity(meta.len() as usize));
    file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_BYTES {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(Some(bytes))
}

fn json<T: DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    let Some(bytes) = read_config(path)? else {
        return Ok(None);
    };
    serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes))
        .map(Some)
        .map_err(|_| ErrorKind::InvalidData.into())
}

fn route(base_url: String, model: String) -> Option<ProviderProfile> {
    if base_url.len() > 2048 || model.trim().is_empty() || model.len() > 256 {
        return None;
    }
    crate::profiles::public_endpoint_url(&base_url).ok()?;
    Some(ProviderProfile {
        base_url,
        model,
        sonnet_model: None,
        opus_model: None,
        haiku_model: None,
        subagent_model: None,
        wire_protocol: None,
        context_window: None,
    })
}

/// Select the configured provider table, never a different table's endpoint.
/// An exported provider can omit its selector when it has just one table.
pub(super) fn codex_profile(config: &str) -> Option<ProviderProfile> {
    if config.len() > MAX_BYTES {
        return None;
    }
    let doc = toml_edit::Document::parse(config.trim_start_matches('\u{feff}')).ok()?;
    let selected = match doc.get("profile") {
        Some(id) => Some(doc.get("profiles")?.get(id.as_str()?)?.as_table_like()?),
        None => None,
    };
    let setting = |field: &str| {
        selected
            .and_then(|p| p.get(field))
            .or_else(|| doc.get(field))
    };
    let model = setting("model")?.as_str()?;
    let tables = doc.get("model_providers")?.as_table_like()?;
    let table = match setting("model_provider") {
        Some(id) => tables.get(id.as_str()?)?,
        None if tables.len() == 1 => tables.iter().next()?.1,
        None => return None,
    };
    if table
        .get("wire_api")
        .is_some_and(|wire| wire.as_str() != Some("responses"))
    {
        return None;
    }
    let mut profile = route(
        table.get("base_url")?.as_str()?.to_owned(),
        model.to_owned(),
    )?;
    profile.context_window = setting("model_context_window")
        .and_then(|v| v.as_integer())
        .and_then(|n| u32::try_from(n).ok())
        .filter(|n| {
            (crate::profiles::MIN_CODEX_CONTEXT_WINDOW..=crate::profiles::MAX_CODEX_CONTEXT_WINDOW)
                .contains(n)
        });
    Some(profile)
}

#[derive(Deserialize)]
struct CodeSettings {
    env: Option<CodeEnv>,
    model: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
struct CodeEnv {
    anthropic_base_url: Option<String>,
    anthropic_model: Option<String>,
    anthropic_default_sonnet_model: Option<String>,
    anthropic_default_opus_model: Option<String>,
    anthropic_default_haiku_model: Option<String>,
    claude_code_subagent_model: Option<String>,
}

impl CodeSettings {
    fn profile(self) -> Option<ProviderProfile> {
        let env = self.env?;
        let model = env
            .anthropic_model
            .or(self.model)
            .or_else(|| env.anthropic_default_sonnet_model.clone())?;
        let mut profile = route(env.anthropic_base_url?, model)?;
        profile.sonnet_model = env.anthropic_default_sonnet_model;
        profile.opus_model = env.anthropic_default_opus_model;
        profile.haiku_model = env.anthropic_default_haiku_model;
        profile.subagent_model = env.claude_code_subagent_model;
        Some(profile)
    }
}

#[derive(Deserialize)]
struct Antigravity {
    gateway: Option<Gateway>,
    models: Option<Models>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Gateway {
    url: Option<String>,
    wire_protocol: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Models {
    default_model_id: Option<String>,
}

impl Antigravity {
    fn profile(self) -> Option<ProviderProfile> {
        let gateway = self.gateway?;
        let mut profile = route(gateway.url?, self.models?.default_model_id?)?;
        let wire = gateway.wire_protocol.as_deref().unwrap_or("openai");
        if !matches!(wire, "openai" | "genai") {
            return None;
        }
        profile.wire_protocol = Some(wire.to_owned());
        Some(profile)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Library {
    applied_id: Option<String>,
    #[serde(default)]
    entries: Vec<Entry>,
}

#[derive(Deserialize)]
struct Entry {
    id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Desktop {
    inference_provider: Option<String>,
    inference_gateway_base_url: Option<String>,
    #[serde(default)]
    inference_models: Vec<DesktopModel>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum DesktopModel {
    Name(String),
    Details {
        name: String,
        #[serde(default)]
        supports1m: bool,
    },
}

impl Desktop {
    fn profile(self) -> Option<ProviderProfile> {
        if self
            .inference_provider
            .as_deref()
            .is_some_and(|p| p != "gateway")
        {
            return None;
        }
        let mut models = self.inference_models.into_iter().map(|entry| match entry {
            DesktopModel::Details {
                name,
                supports1m: true,
            } if !name.to_ascii_lowercase().ends_with("[1m]") => format!("{name}[1m]"),
            DesktopModel::Details { name, .. } | DesktopModel::Name(name) => name,
        });
        let mut profile = route(self.inference_gateway_base_url?, models.next()?)?;
        for model in std::iter::once(profile.model.clone()).chain(models) {
            let lower = model.to_ascii_lowercase();
            if lower.contains("sonnet") {
                profile.sonnet_model.get_or_insert(model);
            } else if lower.contains("opus") {
                profile.opus_model.get_or_insert(model);
            } else if lower.contains("haiku") {
                profile.haiku_model.get_or_insert(model);
            }
        }
        Some(profile)
    }
}

fn safe_card_id(id: &str) -> bool {
    if id.len() > 80
        || id.is_empty()
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
    {
        return false;
    }
    let lower = id.to_ascii_lowercase();
    // Reject reserved data files and Windows device names, even with a .json suffix.
    !matches!(
        lower.as_str(),
        "_meta" | "auth" | "credentials" | "con" | "nul" | "aux" | "prn"
    ) && !(lower.len() == 4
        && (lower.starts_with("com") || lower.starts_with("lpt"))
        && lower.as_bytes()[3].is_ascii_digit())
}

fn desktop_profiles(dir: &Path) -> io::Result<Vec<ProviderProfile>> {
    if !directory(dir)? {
        return Ok(Vec::new());
    }
    let Some(library) = json::<Library>(&dir.join("_meta.json"))? else {
        return Ok(Vec::new());
    };
    let mut ids = std::collections::BTreeSet::new();
    let mut profiles = Vec::new();
    for id in library
        .applied_id
        .into_iter()
        .chain(library.entries.into_iter().filter_map(|e| e.id))
    {
        if !safe_card_id(&id) {
            return Err(ErrorKind::InvalidData.into());
        }
        if !ids.insert(id.to_ascii_lowercase()) {
            continue;
        }
        if ids.len() > MAX_CARDS {
            return Err(ErrorKind::InvalidData.into());
        }
        if let Some(profile) =
            json::<Desktop>(&dir.join(format!("{id}.json")))?.and_then(Desktop::profile)
        {
            profiles.push(profile);
        }
    }
    Ok(profiles)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_reject_loopback_and_private_networks() {
        for base in [
            "http://localhost:80",
            "https://localhost",
            "https://[::1]",
            "https://127.0.0.1",
            "https://192.168.0.1",
        ] {
            assert!(route(base.into(), "demo".into()).is_none(), "{base}");
        }
    }

    #[test]
    fn codex_reads_only_the_selected_table_and_model() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().canonicalize().unwrap();
        let config = r#"
            profile = "custom"
            model = "global"
            [profiles.custom]
            model_provider = "second"
            model = "local"
            [model_providers.first]
            base_url = "https://other.example.test/v1"
            [model_providers.second]
            base_url = "https://gateway.example.test/v1"
            wire_api = "responses"
        "#;
        fs::write(home.join("config.toml"), config).unwrap();
        let profiles = local_profiles(&home, Client::Codex).unwrap();
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].model, "local");
        assert_eq!(profiles[0].base_url, "https://gateway.example.test/v1");
        assert!(codex_profile(&config.replace("responses", "chat")).is_none());
        assert!(codex_profile(&config.replace("profile = \"custom\"", "")).is_none());
        let inline = r#"model = "m"
            model_providers = { demo = { base_url = "https://gateway.example.test/v1" } }"#;
        assert_eq!(codex_profile(inline).unwrap().model, "m");
    }

    #[test]
    fn json_import_keeps_public_models_and_protocol_without_changing_sources() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().canonicalize().unwrap();
        let source = r#"{"env":{"ANTHROPIC_BASE_URL":"https://gateway.example.test",
            "ANTHROPIC_DEFAULT_SONNET_MODEL":"sonnet","ANTHROPIC_DEFAULT_OPUS_MODEL":"opus",
            "CLAUDE_CODE_SUBAGENT_MODEL":"small"},"other":{"ignored":true}}"#;
        fs::write(home.join("settings.json"), source).unwrap();
        let profiles = local_profiles(&home, Client::ClaudeCode).unwrap();
        assert_eq!(profiles[0].model, "sonnet");
        assert_eq!(profiles[0].opus_model.as_deref(), Some("opus"));
        assert_eq!(profiles[0].subagent_model.as_deref(), Some("small"));
        assert_eq!(
            fs::read_to_string(home.join("settings.json")).unwrap(),
            source
        );
        assert!(local_profiles(&home, Client::Antigravity)
            .unwrap()
            .is_empty());
        fs::write(
            home.join("config.json"),
            r#"{"gateway":{"url":"https://gateway.example.test",
            "wireProtocol":"genai"},"models":{"defaultModelId":"gemini"}}"#,
        )
        .unwrap();
        let profiles = local_profiles(&home, Client::Antigravity).unwrap();
        assert_eq!(profiles[0].model, "gemini");
        assert_eq!(profiles[0].wire_protocol.as_deref(), Some("genai"));
    }

    #[test]
    fn desktop_reads_indexed_cards_once_and_rejects_unsafe_names() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().canonicalize().unwrap();
        let dir = home.join("configLibrary");
        fs::create_dir(&dir).unwrap();
        let meta = dir.join("_meta.json");
        fs::write(
            &meta,
            r#"{"appliedId":"demo","entries":[{"id":"demo"},{"id":"missing"}]}"#,
        )
        .unwrap();
        fs::write(
            dir.join("demo.json"),
            r#"{"inferenceProvider":"gateway",
            "inferenceGatewayBaseUrl":"https://gateway.example.test",
            "inferenceModels":[{"name":"sonnet","supports1m":true},"opus","haiku"]}"#,
        )
        .unwrap();
        fs::write(dir.join("unlisted.json"), b"invalid").unwrap();
        let profiles = local_profiles(&home, Client::ClaudeDesktop).unwrap();
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].model, "sonnet[1m]");
        assert_eq!(profiles[0].opus_model.as_deref(), Some("opus"));
        assert_eq!(profiles[0].haiku_model.as_deref(), Some("haiku"));
        for id in ["../sibling", "a:b", "x.json", "AuTh", "_meta", "LPT1"] {
            fs::write(&meta, format!(r#"{{"appliedId":"{id}"}}"#)).unwrap();
            assert!(local_profiles(&home, Client::ClaudeDesktop).is_err());
        }
        let entries: Vec<_> = (0..=MAX_CARDS)
            .map(|id| serde_json::json!({"id": id.to_string()}))
            .collect();
        fs::write(&meta, serde_json::json!({"entries":entries}).to_string()).unwrap();
        assert!(local_profiles(&home, Client::ClaudeDesktop).is_err());
    }

    #[test]
    fn missing_is_empty_and_oversized_or_linked_inputs_are_rejected() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().canonicalize().unwrap();
        assert!(local_profiles(&home.join("missing"), Client::Codex)
            .unwrap()
            .is_empty());
        fs::write(home.join("config.toml"), vec![b' '; MAX_BYTES + 1]).unwrap();
        assert!(local_profiles(&home, Client::Codex).is_err());
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            symlink(home.join("other"), home.join("settings.json")).unwrap();
            symlink(home.join("other"), home.join("configLibrary")).unwrap();
            assert!(local_profiles(&home, Client::ClaudeCode).is_err());
            assert!(local_profiles(&home, Client::ClaudeDesktop).is_err());
        }
    }
}
