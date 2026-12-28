use super::{base_url_without_v1, file, ProfileError, ProfileFiles, ProviderProfile};
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use toml_edit::{value, DocumentMut, Item, Table, TableLike};

pub const CODEX_PROVIDER_ID: &str = "cca_managed";
pub(crate) const MIN_CODEX_CONTEXT_WINDOW: u32 = 4_096;
pub(crate) const MAX_CODEX_CONTEXT_WINDOW: u32 = 10_000_000;
const CONFIG: &str = "config.toml";
const AUTH: &str = "auth.json";
const PROVIDERS: &str = "model_providers";
const SELECTORS: [&str; 2] = ["model_provider", "model"];
const CONTEXT_WINDOW: &str = "model_context_window";
const AUTO_COMPACT_LIMIT: &str = "model_auto_compact_token_limit";
const CONTEXT_LIMITS: [&str; 2] = [CONTEXT_WINDOW, AUTO_COMPACT_LIMIT];

fn auto_compact_token_limit(window: u32) -> u32 {
    ((u64::from(window) * 9) / 10) as u32
}

/// The fields shared by the file adapter and the live App Server edit. They
/// compare by value across App Server's TOML serialization.
#[derive(PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CodexGateway {
    name: String,
    base_url: String,
    wire_api: String,
    requires_openai_auth: bool,
    experimental_bearer_token: String,
}

impl Drop for CodexGateway {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.experimental_bearer_token.zeroize();
    }
}

// Original V4 receipts omitted both limits. A new receipt must explicitly
// bind a missing TOML value (null) so later edits cannot look like legacy data.
#[derive(Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum RecordedLimit {
    Value(Option<u32>),
    #[default]
    #[serde(skip)]
    Unrecorded,
}

#[derive(PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CodexRoute {
    pub model_provider: Option<String>,
    pub model: Option<String>,
    #[serde(default)]
    pub model_context_window: RecordedLimit,
    #[serde(default)]
    pub model_auto_compact_token_limit: RecordedLimit,
    pub gateway: Option<CodexGateway>,
}

impl CodexRoute {
    pub(crate) fn records_limits(&self) -> bool {
        self.model_context_window != RecordedLimit::Unrecorded
            || self.model_auto_compact_token_limit != RecordedLimit::Unrecorded
    }

    // Transitional receipts wrote numbers but omitted nulls. If either side
    // recorded a limit, the remaining omissions are known absent values.
    pub(crate) fn bind_missing_limits(&mut self) {
        for limit in [
            &mut self.model_context_window,
            &mut self.model_auto_compact_token_limit,
        ] {
            if *limit == RecordedLimit::Unrecorded {
                *limit = RecordedLimit::Value(None);
            }
        }
    }
}

fn gateway(item: &Item) -> Result<CodexGateway, ProfileError> {
    read_gateway(item, false)
}

fn host_metadata(k: &str, v: &Item) -> bool {
    (super::timestamp_key(k) && v.as_datetime().is_some())
        || super::host_timestamp(
            k,
            v.as_str(),
            v.as_integer().and_then(|n| u64::try_from(n).ok()),
        )
}

fn read_gateway(item: &Item, recognize_metadata: bool) -> Result<CodexGateway, ProfileError> {
    let entry = table(Some(item))?.ok_or(ProfileError::Invalid(CONFIG))?;
    if entry
        .iter()
        .filter(|(k, v)| !recognize_metadata || !host_metadata(k, v))
        .count()
        != 5
    {
        return Err(ProfileError::Conflict(CONFIG));
    }
    let string = |key| {
        entry
            .get(key)
            .and_then(Item::as_str)
            .map(str::to_owned)
            .ok_or(ProfileError::Conflict(CONFIG))
    };
    Ok(CodexGateway {
        name: string("name")?,
        base_url: string("base_url")?,
        wire_api: string("wire_api")?,
        requires_openai_auth: entry
            .get("requires_openai_auth")
            .and_then(Item::as_bool)
            .ok_or(ProfileError::Conflict(CONFIG))?,
        experimental_bearer_token: string("experimental_bearer_token")?,
    })
}

pub(crate) fn codex_live_route(
    files: &ProfileFiles,
    record_limits: bool,
) -> Result<CodexRoute, ProfileError> {
    let doc = document(file(files, CONFIG)?)?;
    require_unshadowed_route(&doc)?;
    require_builtin_openai(&doc)?;
    let string = |key| {
        doc.get(key)
            .map(|item| {
                item.as_str()
                    .map(str::to_owned)
                    .ok_or(ProfileError::Invalid(CONFIG))
            })
            .transpose()
    };
    let positive_u32 = |key| {
        if !record_limits {
            return Ok(RecordedLimit::Unrecorded);
        }
        doc.get(key)
            .map(|item| {
                item.as_integer()
                    .and_then(|n| u32::try_from(n).ok())
                    .filter(|&n| n > 0)
                    .ok_or(ProfileError::Invalid(CONFIG))
            })
            .transpose()
            .map(RecordedLimit::Value)
    };
    let gateway = table(doc.get(PROVIDERS))?
        .and_then(|t| t.get(CODEX_PROVIDER_ID))
        .map(|item| read_gateway(item, true))
        .transpose()?;
    Ok(CodexRoute {
        model_provider: string("model_provider")?,
        model: string("model")?,
        model_context_window: positive_u32(CONTEXT_WINDOW)?,
        model_auto_compact_token_limit: positive_u32(AUTO_COMPACT_LIMIT)?,
        gateway,
    })
}

// The desktop app updates these tables independently, including during startup.
// Keep every route selector, provider (including the old key) and override in
// the revision. A background write must never authorize a different route.
pub(crate) fn portal_config_identity(
    files: &ProfileFiles,
) -> Result<zeroize::Zeroizing<String>, ProfileError> {
    let mut doc = document(file(files, CONFIG)?)?;
    require_unshadowed_route(&doc)?;
    require_builtin_openai(&doc)?;
    for name in ["plugins", "marketplaces", "mcp_servers", "notify"] {
        doc.remove(name);
    }
    Ok(zeroize::Zeroizing::new(doc.to_string()))
}

pub(super) fn replace_portal_model(
    files: &mut ProfileFiles,
    model: &str,
) -> Result<(), ProfileError> {
    let original = file(files, CONFIG)?;
    let mut doc = document(original)?;
    set_string(&mut doc, "model", model);
    files.insert(CONFIG.into(), Some(encode(&doc, original)));
    Ok(())
}

pub(crate) fn replace_codex_portal_key(
    files: &mut ProfileFiles,
    key: &str,
) -> Result<(), ProfileError> {
    let original = file(files, CONFIG)?;
    let mut doc = document(original)?;
    let provider = &mut doc[PROVIDERS][CODEX_PROVIDER_ID];
    let mut token = value(key);
    if let Some(old) = provider
        .get("experimental_bearer_token")
        .and_then(Item::as_value)
    {
        *token.as_value_mut().unwrap().decor_mut() = old.decor().clone();
    }
    provider["experimental_bearer_token"] = token;
    files.insert(CONFIG.into(), Some(encode(&doc, original)));
    Ok(())
}

fn document(bytes: Option<&[u8]>) -> Result<DocumentMut, ProfileError> {
    std::str::from_utf8(bytes.unwrap_or_default())
        .ok()
        .and_then(|s| s.parse().ok())
        .ok_or(ProfileError::Invalid(CONFIG))
}

fn encode(doc: &DocumentMut, template: Option<&[u8]>) -> Vec<u8> {
    let s = doc.to_string();
    let original = template.unwrap_or_default();
    if original.windows(2).any(|w| w == b"\r\n")
        && original
            .iter()
            .enumerate()
            .all(|(i, b)| *b != b'\n' || i > 0 && original[i - 1] == b'\r')
    {
        s.replace("\r\n", "\n").replace('\n', "\r\n").into_bytes()
    } else {
        s.into_bytes()
    }
}

fn table(item: Option<&Item>) -> Result<Option<&dyn TableLike>, ProfileError> {
    item.map(|i| i.as_table_like().ok_or(ProfileError::Invalid(CONFIG)))
        .transpose()
}

fn auth_object(data: &[u8]) -> Result<Json, ProfileError> {
    let result: Json = serde_json::from_slice(data).map_err(|_| ProfileError::Invalid(AUTH))?;
    if !result.is_object() {
        return Err(ProfileError::Invalid(AUTH));
    }
    Ok(result)
}

fn official_auth(auth: &Json) -> bool {
    // Modern Codex can hold provider-specific or externally refreshed ChatGPT identities.
    // Do not infer a subscription from a leftover tokens object beside a different login.
    ![
        "personal_access_token",
        "bedrock_api_key",
        "bedrock_access_keys",
        "agent_identity",
        "headers",
    ]
    .iter()
    .any(|key| auth.get(*key).is_some_and(|v| !v.is_null()))
        && auth.get("auth_mode").is_none_or(|v| {
            v.is_null() || matches!(v.as_str(), Some("chatgpt" | "chatgptAuthTokens"))
        })
        && auth
            .get("OPENAI_API_KEY")
            .is_none_or(|v| v.is_null() || v.as_str() == Some(""))
        && auth
            .get("tokens")
            .and_then(Json::as_object)
            .is_some_and(|tokens| {
                ["access_token", "refresh_token", "id_token"]
                    .iter()
                    .any(|key| {
                        tokens
                            .get(*key)
                            .and_then(Json::as_str)
                            .is_some_and(|value| !value.is_empty())
                    })
            })
}

pub(crate) fn is_official_auth(data: &[u8]) -> bool {
    auth_object(data).is_ok_and(|auth| official_auth(&auth))
}

fn selected_profile(doc: &DocumentMut) -> Result<Option<&dyn TableLike>, ProfileError> {
    let Some(selected) = doc.get("profile") else {
        return Ok(None);
    };
    let name = selected.as_str().ok_or(ProfileError::Invalid(CONFIG))?;
    let selected = table(doc.get("profiles"))?.and_then(|profiles| profiles.get(name));
    let profile = table(selected)?.ok_or(ProfileError::Conflict(CONFIG))?;
    Ok(Some(profile))
}

fn require_unshadowed_route(doc: &DocumentMut) -> Result<(), ProfileError> {
    if let Some(profile) = selected_profile(doc)? {
        if [
            "model_provider",
            "model",
            "openai_base_url",
            "forced_login_method",
            PROVIDERS,
        ]
        .iter()
        .any(|k| profile.contains_key(k))
        {
            return Err(ProfileError::Conflict(CONFIG));
        }
    }
    Ok(())
}

pub(crate) fn codex_probe_route(
    config: Option<&[u8]>,
) -> Result<Option<super::ProbeRoute>, ProfileError> {
    let doc = document(config)?;
    require_unshadowed_route(&doc)?;
    let gateway = table(doc.get(PROVIDERS))?.and_then(|t| t.get(CODEX_PROVIDER_ID));
    let Some(gateway) = table(gateway)? else {
        return Ok(None);
    };
    let Some(base) = gateway.get("base_url").and_then(Item::as_str) else {
        return Ok(None);
    };
    if doc.get("model_provider").and_then(Item::as_str) != Some(CODEX_PROVIDER_ID)
        || gateway.get("wire_api").and_then(Item::as_str) != Some("responses")
        || gateway.get("requires_openai_auth").and_then(Item::as_bool) != Some(false)
        || gateway.iter().any(|(k, v)| {
            !host_metadata(k, v)
                && !matches!(
                    k,
                    "name"
                        | "base_url"
                        | "wire_api"
                        | "requires_openai_auth"
                        | "experimental_bearer_token"
                )
        })
    {
        return Ok(None);
    }
    match gateway.get("experimental_bearer_token") {
        Some(item) if item.as_str().is_none() => Ok(None),
        token => Ok(Some(super::ProbeRoute::new(
            base,
            token.and_then(Item::as_str),
        ))),
    }
}

/// Only a known built-in subscription identity can be used for selecting history rows.
pub fn official_history_provider(saved: &ProfileFiles) -> Result<String, ProfileError> {
    let doc = document(file(saved, CONFIG)?)?;
    require_unshadowed_route(&doc)?;
    require_builtin_openai(&doc)?;
    if doc
        .get("model_provider")
        .is_some_and(|v| v.as_str() != Some("openai"))
        || table(doc.get(PROVIDERS))?.is_some_and(|t| t.contains_key(CODEX_PROVIDER_ID))
    {
        return Err(ProfileError::Conflict(CONFIG));
    }
    if let Some(data) = file(saved, AUTH)? {
        let auth = auth_object(data)?;
        if !official_auth(&auth) {
            return Err(ProfileError::Conflict(AUTH));
        }
    }
    Ok("openai".to_owned())
}

fn require_builtin_openai(doc: &DocumentMut) -> Result<(), ProfileError> {
    if doc.get("openai_base_url").is_some_and(|v| {
        v.as_str().map(|s| s.trim_end_matches('/')) != Some("https://api.openai.com/v1")
    }) || doc
        .get("forced_login_method")
        .is_some_and(|v| v.as_str() != Some("chatgpt"))
        || table(doc.get(PROVIDERS))?.is_some_and(|t| t.contains_key("openai"))
    {
        return Err(ProfileError::Conflict(CONFIG));
    }
    Ok(())
}

fn set_string(doc: &mut DocumentMut, key: &str, new_value: &str) {
    let mut item = value(new_value);
    if let (Some(old), Some(new)) = (doc.get(key).and_then(Item::as_value), item.as_value_mut()) {
        *new.decor_mut() = old.decor().clone();
    }
    if let Some(previous) = doc.get_mut(key) {
        *previous = item;
    } else {
        doc.insert(key, item);
    }
}

fn set_int(doc: &mut DocumentMut, key: &str, new_value: i64) {
    let mut item = value(new_value);
    if let (Some(old), Some(new)) = (doc.get(key).and_then(Item::as_value), item.as_value_mut()) {
        *new.decor_mut() = old.decor().clone();
    }
    if let Some(previous) = doc.get_mut(key) {
        *previous = item;
    } else {
        doc.insert(key, item);
    }
}

pub(super) fn provider(
    current: &ProfileFiles,
    profile: &ProviderProfile,
    api_key: &str,
    display_name: Option<&str>,
) -> Result<ProfileFiles, ProfileError> {
    official_history_provider(current)?;
    let bytes = file(current, CONFIG)?;
    let mut doc = document(bytes)?;
    set_string(&mut doc, "model_provider", CODEX_PROVIDER_ID);
    set_string(&mut doc, "model", &profile.model);
    if let Some(window) = profile.context_window {
        let selected = selected_profile(&doc)?;
        for key in CONTEXT_LIMITS {
            if selected.is_some_and(|profile| profile.contains_key(key)) {
                return Err(ProfileError::Conflict(CONFIG));
            }
            if doc.get(key).is_some_and(|item| item.as_integer().is_none()) {
                return Err(ProfileError::Invalid(CONFIG));
            }
        }
        set_int(&mut doc, CONTEXT_WINDOW, i64::from(window));
        set_int(
            &mut doc,
            AUTO_COMPACT_LIMIT,
            i64::from(auto_compact_token_limit(window)),
        );
    }
    let mut gateway = Table::new();
    let name = display_name
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.contains(char::is_control))
        .unwrap_or("CCA");
    gateway.insert("name", value(name));
    gateway.insert(
        "base_url",
        value(format!("{}/v1", base_url_without_v1(&profile.base_url))),
    );
    gateway.insert("wire_api", value("responses"));
    gateway.insert("requires_openai_auth", value(false));
    gateway.insert("experimental_bearer_token", value(api_key));
    if !doc.contains_key(PROVIDERS) {
        let mut container = Table::new();
        container.set_implicit(true);
        doc.insert(PROVIDERS, Item::Table(container));
    }
    let parent = doc
        .get_mut(PROVIDERS)
        .ok_or(ProfileError::Invalid(CONFIG))?;
    let inline = parent.is_inline_table();
    let child = if inline {
        Item::Value(gateway.into_inline_table().into())
    } else {
        Item::Table(gateway)
    };
    parent
        .as_table_like_mut()
        .ok_or(ProfileError::Invalid(CONFIG))?
        .insert(CODEX_PROVIDER_ID, child);
    let mut result = current.clone();
    result.insert(CONFIG.into(), Some(encode(&doc, bytes)));
    Ok(result)
}

fn restore_config(
    current: Option<&[u8]>,
    saved: Option<&[u8]>,
    applied: Option<&[u8]>,
    manage_limits: bool,
) -> Result<Option<Vec<u8>>, ProfileError> {
    if current == saved {
        return Ok(saved.map(<[u8]>::to_vec));
    }
    let mut doc = document(current)?;
    let old = document(saved)?;
    let after = document(applied)?;
    for name in SELECTORS {
        let now = doc.get(name);
        let equals = |x: Option<&Item>, y: Option<&Item>| match (x, y) {
            (Some(a), Some(b)) => a.as_str().is_some() && a.as_str() == b.as_str(),
            (None, None) => true,
            _ => false,
        };
        if equals(now, old.get(name)) {
            continue;
        }
        // Users routinely switch models inside Codex Desktop (e.g. picking another gateway model
        // from the model selector) while on `cca_managed`. Treat `model` drift as an ordinary
        // preference and restore the saved official model cleanly, while still failing closed if
        // `model_provider` itself was pointed at an unrecognized third-party provider.
        if name != "model" && !equals(now, after.get(name)) {
            return Err(ProfileError::Conflict(CONFIG));
        }
        if let Some(prior) = old.get(name) {
            let mut prior = prior.clone();
            if let (Some(p), Some(c), Some(a)) = (
                prior.as_value_mut(),
                now.and_then(Item::as_value),
                after.get(name).and_then(Item::as_value),
            ) {
                if c.decor() != a.decor() {
                    *p.decor_mut() = c.decor().clone();
                }
            }
            if let Some(existing) = doc.get_mut(name) {
                *existing = prior;
            } else {
                doc.insert(name, prior);
            }
        } else {
            doc.remove(name);
        }
    }
    let int_equals = |x: Option<&Item>, y: Option<&Item>| match (x, y) {
        (Some(a), Some(b)) => a.as_integer().is_some() && a.as_integer() == b.as_integer(),
        (None, None) => true,
        _ => false,
    };
    for name in CONTEXT_LIMITS {
        // Legacy portal edits copied the full user file to "applied". Even a
        // perfectly matching pair of numbers is not proof of ownership.
        if !manage_limits {
            continue;
        }
        for candidate in [doc.get(name), old.get(name), after.get(name)]
            .into_iter()
            .flatten()
        {
            if candidate.as_integer().is_none() {
                return Err(ProfileError::Invalid(CONFIG));
            }
        }
        // Leave user-edited context limits untouched when the applied profile did not set them.
        if int_equals(after.get(name), old.get(name)) {
            continue;
        }
        let now = doc.get(name);
        if int_equals(now, old.get(name)) {
            continue;
        }
        // A model switch may adjust either managed token budget. Accept the
        // same positive u32 range as the live route reader, but never replace
        // malformed data or take ownership of an untouched preference.
        if now.is_some_and(|item| {
            item.as_integer()
                .and_then(|value| u32::try_from(value).ok())
                .is_none_or(|value| value == 0)
        }) {
            return Err(ProfileError::Invalid(CONFIG));
        }
        if let Some(prior) = old.get(name) {
            let mut prior = prior.clone();
            if let (Some(p), Some(c), Some(a)) = (
                prior.as_value_mut(),
                now.and_then(Item::as_value),
                after.get(name).and_then(Item::as_value),
            ) {
                if c.decor() != a.decor() {
                    *p.decor_mut() = c.decor().clone();
                }
            }
            if let Some(existing) = doc.get_mut(name) {
                *existing = prior;
            } else {
                doc.insert(name, prior);
            }
        } else {
            doc.remove(name);
        }
    }
    let now = table(doc.get(PROVIDERS))?.and_then(|t| t.get(CODEX_PROVIDER_ID));
    let expected = table(after.get(PROVIDERS))?.and_then(|t| t.get(CODEX_PROVIDER_ID));
    if let Some(entry) = now {
        if Some(gateway(entry)?) != expected.map(gateway).transpose()? {
            return Err(ProfileError::Conflict(CONFIG));
        }
        let providers = doc
            .get_mut(PROVIDERS)
            .and_then(Item::as_table_like_mut)
            .ok_or(ProfileError::Invalid(CONFIG))?;
        providers.remove(CODEX_PROVIDER_ID);
        if providers.is_empty() && !old.contains_key(PROVIDERS) {
            doc.remove(PROVIDERS);
        }
    }
    // Legacy portal edits sometimes recorded the entire live file as
    // "applied", including newer MCP entries. Equality with that snapshot
    // alone is not sufficient proof that the original bytes can replace it.
    if current == applied && doc.to_string() == old.to_string() {
        return Ok(saved.map(<[u8]>::to_vec));
    }
    let result = encode(&doc, current);
    Ok((saved.is_some() || !result.iter().all(u8::is_ascii_whitespace)).then_some(result))
}

pub(super) fn official(
    current: &ProfileFiles,
    saved: &ProfileFiles,
    applied: &ProfileFiles,
    manage_limits: bool,
) -> Result<ProfileFiles, ProfileError> {
    let mut result = current.clone();
    let cfg = restore_config(
        file(current, CONFIG)?,
        file(saved, CONFIG)?,
        file(applied, CONFIG)?,
        manage_limits,
    )?;
    result.insert(CONFIG.into(), cfg);
    let now = file(current, AUTH)?;
    let prior = file(saved, AUTH)?;
    // The managed gateway does not own refreshed OAuth tokens, including ones
    // a legacy key edit copied into its applied snapshot.
    let restored = if now == prior || now.is_none() {
        prior
    } else {
        if let Some(data) = now {
            if !official_auth(&auth_object(data)?) {
                return Err(ProfileError::Conflict(AUTH));
            }
        }
        now
    };
    result.insert(AUTH.into(), restored.map(<[u8]>::to_vec));
    official_history_provider(&result)?;
    Ok(result)
}

#[test]
fn readonly_codex_route_ignores_host_timestamps_but_not_controls() {
    let doc = |extra: &str| {
        format!(
            r#"model_provider = "cca_managed"
[model_providers.cca_managed]
name = "Example"
wire_api = "responses"
base_url = "https://example.invalid/v1"
requires_openai_auth = false
experimental_bearer_token = "test-only"
{extra}
"#
        )
    };
    for extra in [
        "updatedAt = 1730010100",
        "updatedAt = \"2026-12-28T08:00:00Z\"",
    ] {
        let data = doc(extra).into_bytes();
        let files = ProfileFiles::from([(CONFIG.to_string(), Some(data.clone()))]);
        assert!(codex_probe_route(Some(&data)).unwrap().is_some());
        assert!(codex_live_route(&files, true).unwrap().gateway.is_some());
        assert_eq!(file(&files, CONFIG).unwrap().unwrap(), data);
        assert!(gateway(&document(Some(&data)).unwrap()[PROVIDERS][CODEX_PROVIDER_ID]).is_err());
    }
    for extra in [
        "updatedAt = { proxy = true }",
        "http_headers = {}",
        "env_key = 'other'",
        "proxy = 'bad'",
        "auth = {}",
    ] {
        let data = doc(extra);
        assert!(codex_probe_route(Some(data.as_bytes())).unwrap().is_none());
    }
}

#[test]
fn agy_review_codex_native_toml_timestamps_are_readonly() {
    for field in [
        "created_at = 2026-12-25T15:01:02Z",
        "updated_at = 1784000000",
        "updatedAt = 2026-12-28T10:20:30+08:00",
        "created_at = '2026-12-28'",
    ] {
        let bytes = format!(
            r#"model_provider = "cca_managed"
[model_providers.cca_managed]
name = "Fixture"
wire_api = "responses"
base_url = "https://gateway.example.test/v1"
requires_openai_auth = false
experimental_bearer_token = "synthetic"
{field}
"#
        )
        .into_bytes();
        assert!(
            codex_probe_route(Some(&bytes)).unwrap().is_some(),
            "{field}"
        );
        let live = ProfileFiles::from([(CONFIG.into(), Some(bytes.clone()))]);
        assert!(codex_live_route(&live, true).unwrap().gateway.is_some());
        assert!(gateway(&document(Some(&bytes)).unwrap()[PROVIDERS][CODEX_PROVIDER_ID]).is_err());
    }
}
