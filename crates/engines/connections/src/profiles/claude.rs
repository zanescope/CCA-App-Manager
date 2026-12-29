use super::json::{merge_field, object, set, store_restored, Object};
use super::{base_url_without_v1, file, Client, ProfileError, ProfileFiles, ProviderProfile};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub(super) const SETTINGS: &str = "settings.json";
pub(super) const DESKTOP: &str = "claude_desktop_config.json";
pub(super) const META: &str = "configLibrary/_meta.json";
const ID: &str = "7dcf4976-a81d-4e4d-9bdc-cd142f5b4f8b";
pub(crate) const GATEWAY: &str = "configLibrary/7dcf4976-a81d-4e4d-9bdc-cd142f5b4f8b.json";
const ENV: [&str; 8] = [
    "ANTHROPIC_BASE_URL",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_MODEL",
    "ANTHROPIC_DEFAULT_SONNET_MODEL",
    "ANTHROPIC_DEFAULT_OPUS_MODEL",
    "ANTHROPIC_DEFAULT_HAIKU_MODEL",
    "CLAUDE_CODE_SUBAGENT_MODEL",
];

fn env(settings: &Object) -> Result<Object, ProfileError> {
    settings
        .get("env")
        .map(|o| {
            o.as_object()
                .cloned()
                .ok_or(ProfileError::Invalid(SETTINGS))
        })
        .transpose()
        .map(Option::unwrap_or_default)
}

fn check_code_routing(vars: &Object) -> Result<(), ProfileError> {
    for key in [
        "CLAUDE_CODE_USE_BEDROCK",
        "CLAUDE_CODE_USE_VERTEX",
        "CLAUDE_CODE_USE_FOUNDRY",
    ] {
        if vars
            .get(key)
            .is_some_and(|v| !matches!(v.as_str(), Some("0" | "false" | "")))
        {
            return Err(ProfileError::Conflict(SETTINGS));
        }
    }
    if vars.contains_key("ANTHROPIC_CUSTOM_HEADERS") {
        return Err(ProfileError::Conflict(SETTINGS));
    }
    Ok(())
}

pub(super) fn code_provider(
    current: &ProfileFiles,
    profile: &ProviderProfile,
    api_key: &str,
) -> Result<ProfileFiles, ProfileError> {
    let mut settings = object(file(current, SETTINGS)?, SETTINGS)?;
    let mut vars = env(&settings)?;
    if settings
        .get("forceLoginMethod")
        .is_some_and(|v| v.as_str() != Some("claudeai"))
    {
        return Err(ProfileError::Conflict(SETTINGS));
    }
    check_code_routing(&vars)?;
    if vars.contains_key("CLAUDE_CODE_OAUTH_TOKEN") {
        return Err(ProfileError::Conflict(SETTINGS));
    }
    let values = [
        ("ANTHROPIC_BASE_URL", base_url_without_v1(&profile.base_url)),
        ("ANTHROPIC_AUTH_TOKEN", api_key),
        ("ANTHROPIC_MODEL", &profile.model),
        (
            "ANTHROPIC_DEFAULT_SONNET_MODEL",
            profile.sonnet_model.as_ref().unwrap_or(&profile.model),
        ),
        (
            "ANTHROPIC_DEFAULT_OPUS_MODEL",
            profile.opus_model.as_ref().unwrap_or(&profile.model),
        ),
        (
            "ANTHROPIC_DEFAULT_HAIKU_MODEL",
            profile.haiku_model.as_ref().unwrap_or(&profile.model),
        ),
        (
            "CLAUDE_CODE_SUBAGENT_MODEL",
            profile.subagent_model.as_ref().unwrap_or(&profile.model),
        ),
    ];
    vars.remove("ANTHROPIC_API_KEY");
    for (k, v) in values {
        vars.insert(k.into(), v.into());
    }
    settings.insert("env".into(), Value::Object(vars));
    settings.insert("model".into(), Value::String(profile.model.clone()));
    settings.remove("apiKeyHelper");
    let mut out = current.clone();
    set(&mut out, SETTINGS, &settings);
    Ok(out)
}

fn code_official(
    out: &mut ProfileFiles,
    saved: &ProfileFiles,
    applied: &ProfileFiles,
) -> Result<(), ProfileError> {
    let prior = file(saved, SETTINGS)?;
    let old = object(prior, SETTINGS)?;
    let after = object(file(applied, SETTINGS)?, SETTINGS)?;
    let now = file(out, SETTINGS)?;
    if now.is_none() && prior.is_some() {
        return Err(ProfileError::Conflict(SETTINGS));
    }
    let mut settings = object(now, SETTINGS)?;
    let mut vars = env(&settings)?;
    let applied_env = env(&after)?;
    let empty = Object::new();
    let official_env = env(&old)?;
    // A model explicitly chosen in a clean subscription profile is a user preference.
    // A model paired with old API credentials belongs to the replaced gateway.
    let clean_subscription = !has_api_route(&old, &official_env);
    for key in ENV {
        let original = if clean_subscription {
            &official_env
        } else {
            &empty
        };
        merge_field(&mut vars, key, original, &applied_env, SETTINGS)?;
    }
    merge_field(&mut settings, "apiKeyHelper", &empty, &after, SETTINGS)?;
    merge_field(
        &mut settings,
        "model",
        if clean_subscription { &old } else { &empty },
        &after,
        SETTINGS,
    )?;
    if vars.is_empty() && !old.contains_key("env") {
        settings.remove("env");
    } else {
        settings.insert("env".into(), Value::Object(vars));
    }
    store_restored(out, SETTINGS, prior, &old, &settings);
    Ok(())
}

pub(super) fn models(profile: &ProviderProfile) -> Result<Vec<Value>, ProfileError> {
    let mut result = Vec::<Value>::new();
    for model in std::iter::once(Some(&profile.model))
        .chain([
            profile.sonnet_model.as_ref(),
            profile.opus_model.as_ref(),
            profile.haiku_model.as_ref(),
            profile.subagent_model.as_ref(),
        ])
        .flatten()
    {
        let (name, long) = if model.to_ascii_lowercase().ends_with("[1m]") {
            (model[..model.len() - 4].trim_end(), true)
        } else {
            (model.as_str(), false)
        };
        if name.is_empty() {
            return Err(ProfileError::Invalid("model"));
        }
        if let Some(entry) = result.iter_mut().find(|v| v["name"].as_str() == Some(name)) {
            if long {
                entry["supports1m"] = true.into();
            }
        } else {
            let mut entry = json!({"name":name});
            if long {
                entry["supports1m"] = true.into();
            }
            result.push(entry);
        }
    }
    Ok(result)
}

fn entries(meta: &Object) -> Result<Vec<Value>, ProfileError> {
    meta.get("entries")
        .map(|v| v.as_array().cloned().ok_or(ProfileError::Invalid(META)))
        .transpose()
        .map(Option::unwrap_or_default)
}

fn managed(v: &Value) -> bool {
    v.get("id").and_then(Value::as_str) == Some(ID)
}

/// If `_meta.json` points `appliedId` at a non-CCA single-segment entry ID, return its
/// relative path under `configLibrary/` so the caller can read it safely for inspection.
pub(crate) fn desktop_applied_entry_rel_path(
    current: &ProfileFiles,
) -> Result<Option<String>, ProfileError> {
    let meta = object(file(current, META)?, META)?;
    let Some(id) = meta.get("appliedId").and_then(Value::as_str) else {
        return Ok(None);
    };
    if id.is_empty()
        || id == ID
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Ok(None);
    }
    Ok(Some(format!("configLibrary/{id}.json")))
}

pub(crate) fn desktop_probe_route(
    current: &ProfileFiles,
) -> Result<Option<super::ProbeRoute>, ProfileError> {
    let settings = object(file(current, DESKTOP)?, DESKTOP)?;
    let meta = object(file(current, META)?, META)?;
    let gateway = object(file(current, GATEWAY)?, GATEWAY)?;
    let Some(base) = gateway
        .get("inferenceGatewayBaseUrl")
        .and_then(Value::as_str)
    else {
        return Ok(None);
    };
    if settings.get("deploymentMode").and_then(Value::as_str) != Some("3p")
        || meta.get("appliedId").and_then(Value::as_str) != Some(ID)
        || entries(&meta)?
            .iter()
            .filter(|entry| managed(entry))
            .count()
            != 1
        || gateway.get("inferenceProvider").and_then(Value::as_str) != Some("gateway")
        || gateway.get("deploymentMode").and_then(Value::as_str) != Some("3p")
        || gateway
            .get("inferenceCredentialKind")
            .and_then(Value::as_str)
            != Some("static")
        || gateway
            .get("inferenceGatewayAuthScheme")
            .and_then(Value::as_str)
            != Some("bearer")
        || gateway.iter().any(|(key, v)| {
            !super::host_timestamp(key, v.as_str(), v.as_u64())
                && !matches!(
                    key.as_str(),
                    "inferenceProvider"
                        | "deploymentMode"
                        | "inferenceCredentialKind"
                        | "inferenceGatewayAuthScheme"
                        | "inferenceGatewayBaseUrl"
                        | "inferenceGatewayApiKey"
                        | "inferenceModels"
                )
        })
    {
        return Ok(None);
    }
    match gateway.get("inferenceGatewayApiKey") {
        Some(value) if !value.is_string() && !value.is_null() => Ok(None),
        token => Ok(Some(super::ProbeRoute::new(
            base,
            token.and_then(Value::as_str),
        ))),
    }
}

/// A native restart may replace only the gateway credential with its OS-encrypted encoding.
fn same_gateway(now: &Object, expected: &Object) -> bool {
    let key = "inferenceGatewayApiKey";
    now.get(key)
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty())
        && expected.contains_key(key)
        && now.len() == expected.len()
        && now
            .iter()
            .all(|(k, v)| k == key || expected.get(k) == Some(v))
}

/// The in-app switch updates these selectors without writing CCA's transaction
/// pointer. A retained gateway file alone does not mean it is in use.
pub(crate) fn desktop_is_official(
    live: &ProfileFiles,
    applied_entry: Option<&[u8]>,
) -> Result<bool, ProfileError> {
    let settings = object(file(live, DESKTOP)?, DESKTOP)?;
    let meta = object(file(live, META)?, META)?;
    if let Some(id) = meta
        .get("appliedId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        if id == ID {
            return Ok(false);
        }
        if !is_official_desktop_entry(applied_entry)? {
            // The plugin can select a stock Default entry before its empty
            // backing file exists. Don't infer Official for an unknown ID.
            if applied_entry.is_some()
                || !entries(&meta)?.iter().any(|v| {
                    v.get("id").and_then(Value::as_str) == Some(id)
                        && v.get("name")
                            .and_then(Value::as_str)
                            .is_some_and(|n| n.eq_ignore_ascii_case("Default"))
                })
            {
                return Ok(false);
            }
        }
    }
    Ok(check_desktop_mode(&settings, &meta, applied_entry).is_ok())
}

pub(crate) fn desktop_gateway_matches(
    live: &ProfileFiles,
    applied: &ProfileFiles,
) -> Result<bool, ProfileError> {
    Ok(same_gateway(
        &object(file(live, GATEWAY)?, GATEWAY)?,
        &object(file(applied, GATEWAY)?, GATEWAY)?,
    ))
}

fn omit_observed_timestamps(obj: &mut Object) {
    obj.retain(|name, v| !super::host_timestamp(name, v.as_str(), v.as_u64()));
}

/// Status may ignore desktop-generated timestamps. Never pass normalized
/// objects to the switch, restore or key replacement paths.
pub(crate) fn observed_desktop_gateway(
    live: &ProfileFiles,
    applied: &ProfileFiles,
) -> Result<bool, ProfileError> {
    let settings = object(file(live, DESKTOP)?, DESKTOP)?;
    let meta = object(file(live, META)?, META)?;
    if !selected_profile_matches(&settings, &meta, applied, true)? {
        return Ok(false);
    }
    let mut now = object(file(live, GATEWAY)?, GATEWAY)?;
    let mut expected = object(file(applied, GATEWAY)?, GATEWAY)?;
    omit_observed_timestamps(&mut now);
    omit_observed_timestamps(&mut expected);
    Ok(same_gateway(&now, &expected))
}

fn selected_profile_matches(
    settings: &Object,
    meta: &Object,
    applied: &ProfileFiles,
    observe: bool,
) -> Result<bool, ProfileError> {
    fn selected(meta: &Object, observe: bool) -> Result<Object, ProfileError> {
        let mut records = entries(meta)?.into_iter().filter(managed);
        let mut item = records
            .next()
            .and_then(|v| v.as_object().cloned())
            .ok_or(ProfileError::Conflict(META))?;
        if records.next().is_some() {
            return Err(ProfileError::Conflict(META));
        }
        if observe {
            omit_observed_timestamps(&mut item);
        }
        Ok(item)
    }
    Ok(
        settings.get("deploymentMode").and_then(Value::as_str) == Some("3p")
            && meta.get("appliedId").and_then(Value::as_str) == Some(ID)
            && !has_desktop_third_party_keys(settings)
            && selected(meta, observe)? == selected(&object(file(applied, META)?, META)?, observe)?,
    )
}

/// Desktop can reselect the CCA entry itself and re-encode the gateway token
/// while the workbench still records Official. Treat only that *active* entry
/// like a running provider. Never accept a changed inactive file or reuse its
/// token for authentication. Keep its exact bytes for the return to Official.
pub(crate) fn reselected_desktop_baseline(
    live: &ProfileFiles,
    prior: &ProfileFiles,
    applied: &ProfileFiles,
) -> Result<Option<ProfileFiles>, ProfileError> {
    let mut settings = object(file(live, DESKTOP)?, DESKTOP)?;
    let mut meta = object(file(live, META)?, META)?;
    if settings.get("deploymentMode").and_then(Value::as_str) != Some("3p")
        || meta.get("appliedId").and_then(Value::as_str) != Some(ID)
    {
        return Ok(None);
    }
    if !selected_profile_matches(&settings, &meta, applied, false)?
        || !desktop_gateway_matches(live, applied)?
    {
        return Err(ProfileError::Conflict(GATEWAY));
    }
    let records = entries(&meta)?;
    let old_meta = object(file(prior, META)?, META)?;
    settings.insert("deploymentMode".into(), "1p".into());
    if let Some(id) = old_meta
        .get("appliedId")
        .and_then(Value::as_str)
        .filter(|id| {
            *id != ID
                && records
                    .iter()
                    .any(|entry| entry.get("id").and_then(Value::as_str) == Some(*id))
        })
    {
        meta.insert("appliedId".into(), id.into());
    } else {
        meta.remove("appliedId");
    }
    let mut baseline = live.clone();
    set(&mut baseline, DESKTOP, &settings);
    set(&mut baseline, META, &meta);
    Ok(Some(baseline))
}

pub(super) fn desktop_provider(
    current: &ProfileFiles,
    profile: &ProviderProfile,
    api_key: &str,
    previous: Option<(&ProfileFiles, &str)>,
    dormant: Option<&DormantGateway>,
    applied_entry: Option<&[u8]>,
) -> Result<ProfileFiles, ProfileError> {
    desktop_provider_with_mode(
        current,
        profile,
        api_key,
        previous,
        dormant,
        applied_entry,
        "3p",
    )
}

/// Write a dormant CCA-managed 3P profile into `configLibrary/` while keeping
/// `claude_desktop_config.json` on `"1p"` so the running 1P Claude Desktop does not need
/// to exit and its in-process portal can immediately switch into 3P on demand.
pub(super) fn desktop_dormant_provider(
    current: &ProfileFiles,
    profile: &ProviderProfile,
    api_key: &str,
    previous: Option<(&ProfileFiles, &str)>,
    dormant: Option<&DormantGateway>,
    applied_entry: Option<&[u8]>,
) -> Result<ProfileFiles, ProfileError> {
    desktop_provider_with_mode(
        current,
        profile,
        api_key,
        previous,
        dormant,
        applied_entry,
        "1p",
    )
}

/// Compare the complete gateway emitted for Desktop. Two provider rows
/// can render identically even if their CLI-only preferences differ.
pub(crate) fn desktop_gateway(
    profile: &ProviderProfile,
    api_key: &str,
) -> Result<Value, ProfileError> {
    Ok(
        json!({"inferenceProvider":"gateway","deploymentMode":"3p","inferenceCredentialKind":"static","inferenceGatewayBaseUrl":base_url_without_v1(&profile.base_url),
        "inferenceGatewayApiKey":api_key,"inferenceGatewayAuthScheme":"bearer","inferenceModels":models(profile)?}),
    )
}

fn desktop_provider_with_mode(
    current: &ProfileFiles,
    profile: &ProviderProfile,
    api_key: &str,
    previous: Option<(&ProfileFiles, &str)>,
    dormant: Option<&DormantGateway>,
    applied_entry: Option<&[u8]>,
    deployment_mode: &str,
) -> Result<ProfileFiles, ProfileError> {
    let mut settings = object(file(current, DESKTOP)?, DESKTOP)?;
    let mut meta = object(file(current, META)?, META)?;
    let mut entries = entries(&meta)?;
    let gateway_now = file(current, GATEWAY)?;
    let mut owned = entries.iter().filter(|v| managed(v));
    let entry = owned.next();
    let previous_gateway = match (gateway_now, entry, previous) {
        (None, None, _) if dormant.is_none_or(|proof| matches!(proof, DormantGateway::Absent)) => {
            None
        }
        (Some(data), Some(record), Some((previous, _))) if owned.next().is_none() => {
            let expected = object(file(previous, GATEWAY)?, GATEWAY)?;
            let old_meta = object(file(previous, META)?, META)?;
            let now = object(Some(data), GATEWAY)?;
            let trusted = match dormant {
                Some(proof) => proof.matches(Some(data)),
                None => same_gateway(&now, &expected),
            };
            if !trusted
                || !self::entries(&old_meta)?
                    .iter()
                    .any(|v| managed(v) && v == record)
            {
                return Err(ProfileError::Conflict(GATEWAY));
            }
            // A legacy or active slot without a sealed proof can establish ownership
            // of the installation, but a changed opaque token may belong to anybody.
            Some(now)
        }
        _ => return Err(ProfileError::Conflict(GATEWAY)),
    };
    let owned_applied =
        previous_gateway.is_some() && meta.get("appliedId").and_then(Value::as_str) == Some(ID);
    if !owned_applied {
        check_desktop_mode(&settings, &meta, applied_entry)?;
    }
    // The applied entry controls inference. The separate 3p preference also covers
    // releases that remember the user's last choice at sign-in.
    let gateway = desktop_gateway(profile, api_key)?;
    if previous_gateway.is_none() {
        entries.push(json!({"id":ID,"name":"CCA"}));
    }
    meta.insert("entries".into(), entries.into());
    if deployment_mode == "3p" {
        meta.insert("appliedId".into(), ID.into());
    } else if meta.get("appliedId").and_then(Value::as_str) == Some(ID) {
        let default_id = meta
            .get("entries")
            .and_then(Value::as_array)
            .and_then(|list| {
                list.iter().find_map(|entry| {
                    let id = entry.get("id").and_then(Value::as_str)?;
                    let name = entry.get("name").and_then(Value::as_str)?;
                    (id != ID && name.eq_ignore_ascii_case("Default")).then(|| id.to_owned())
                })
            });
        match default_id {
            Some(id) => {
                meta.insert("appliedId".into(), id.into());
            }
            None => {
                meta.remove("appliedId");
            }
        }
    }
    settings.insert("deploymentMode".into(), deployment_mode.into());
    let mut out = current.clone();
    let desired_gateway = gateway.as_object().expect("object literal");
    if !previous_gateway
        .as_ref()
        .is_some_and(|now| now == desired_gateway)
    {
        set(&mut out, GATEWAY, desired_gateway);
    }
    set(&mut out, META, &meta);
    set(&mut out, DESKTOP, &settings);
    Ok(out)
}

/// A seal binds the exact inactive file, including an expected absence. It
/// authenticates the preimage for replacement, never the credential it contains.
#[derive(Serialize, Deserialize)]
pub(crate) enum DormantGateway {
    Absent,
    Present(String),
}

fn opaque_gateway<'a>(
    raw: Option<&'a [u8]>,
    keys: &[Option<&str>],
) -> Result<Option<&'a [u8]>, ProfileError> {
    let Some(bytes) = raw else {
        return Ok(None);
    };
    let gateway = object(Some(bytes), GATEWAY)?;
    let token = gateway
        .get("inferenceGatewayApiKey")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(ProfileError::Conflict(GATEWAY))?;
    Ok((!keys.contains(&Some(token))).then_some(bytes))
}

// Preserve both sides without treating an opaque token as a login credential:
// restore the original official-side bytes first, then the live or last provider-side bytes.
fn inactive_gateway(
    baseline: &ProfileFiles,
    live: Option<&[u8]>,
    last_provider: Option<&str>,
    keys: &[Option<&str>],
) -> Result<Option<Vec<u8>>, ProfileError> {
    for raw in [
        file(baseline, GATEWAY)?,
        live,
        last_provider.map(str::as_bytes),
    ] {
        if let Some(data) = opaque_gateway(raw, keys)? {
            return Ok(Some(data.to_vec()));
        }
    }
    Ok(None)
}

pub(crate) fn displaced_gateway(
    live: &ProfileFiles,
    official: &ProfileFiles,
    keys: &[Option<&str>],
) -> Result<Option<String>, ProfileError> {
    let raw = file(live, GATEWAY)?;
    if raw == file(official, GATEWAY)? {
        return Ok(None);
    }
    opaque_gateway(raw, keys)?
        .map(|bytes| {
            std::str::from_utf8(bytes)
                .map(str::to_owned)
                .map_err(|_| ProfileError::Invalid(GATEWAY))
        })
        .transpose()
}
impl DormantGateway {
    pub(crate) fn freeze(files: &ProfileFiles) -> Result<Self, ProfileError> {
        Ok(file(files, GATEWAY)?.map_or(Self::Absent, |raw| {
            Self::Present(tx_engine::sha256_hex(raw))
        }))
    }
    fn matches(&self, raw: Option<&[u8]>) -> bool {
        match self {
            Self::Absent => raw.is_none(),
            Self::Present(hash) => raw.is_some_and(|v| tx_engine::sha256_hex(v) == *hash),
        }
    }
    pub(crate) fn matches_files(&self, files: &ProfileFiles) -> Result<bool, ProfileError> {
        Ok(self.matches(file(files, GATEWAY)?))
    }
}

/// The publication marker covers both files. Retain only the authenticated
/// gateway digest and exact managed metadata record in the protected intent.
#[derive(Serialize, Deserialize)]
pub(crate) struct DesktopRetirement {
    gateway: DormantGateway,
    entry: Value,
}

impl DesktopRetirement {
    pub(crate) fn plan(
        live: &ProfileFiles,
        applied: &ProfileFiles,
        proof: DormantGateway,
        applied_entry: Option<&[u8]>,
    ) -> Result<Option<Self>, ProfileError> {
        if !desktop_is_official(live, applied_entry)? || !proof.matches_files(live)? {
            return Err(ProfileError::Conflict(GATEWAY));
        }
        let list = entries(&object(file(live, META)?, META)?)?;
        let mut ours = list.iter().filter(|v| managed(v));
        let Some(entry) = ours.next() else {
            if file(live, GATEWAY)?.is_some() {
                return Err(ProfileError::Conflict(META));
            }
            return Ok(None);
        };
        let recorded = entries(&object(file(applied, META)?, META)?)?;
        if ours.next().is_some() || recorded.iter().find(|row| managed(row)) != Some(entry) {
            return Err(ProfileError::Conflict(META));
        }
        Ok(Some(Self {
            gateway: proof,
            entry: entry.clone(),
        }))
    }

    /// A retry may find only the UUID entry left after an interrupted unlink.
    /// Merge the latest unrelated entries and settings on every replay.
    pub(crate) fn apply(
        &self,
        live: &ProfileFiles,
        applied_entry: Option<&[u8]>,
    ) -> Result<ProfileFiles, ProfileError> {
        let present = file(live, GATEWAY)?.is_some();
        if !desktop_is_official(live, applied_entry)?
            || (present && !self.gateway.matches_files(live)?)
        {
            return Err(ProfileError::Conflict(GATEWAY));
        }
        let mut meta = object(file(live, META)?, META)?;
        let mut list = entries(&meta)?;
        let mut ours = list.iter().filter(|v| managed(v));
        let mut result = live.clone();
        match ours.next() {
            Some(row) if row == &self.entry && ours.next().is_none() => {
                list.retain(|row| !managed(row));
                meta.insert("entries".into(), list.into());
                set(&mut result, META, &meta);
                result.insert(GATEWAY.into(), None);
            }
            None if !present => {}
            _ => return Err(ProfileError::Conflict(META)),
        }
        Ok(result)
    }
}

/// Native restart can re-encode the gateway key independently of both selector files.
/// Compare each owned selector and entry with the recorded alternatives, retaining
/// unrelated Desktop settings, preference order and the exact bytes of an opaque key.
#[allow(clippy::too_many_arguments)]
pub(crate) fn interrupted_desktop_official(
    live: &ProfileFiles,
    before: &ProfileFiles,
    baseline: &ProfileFiles,
    after: &ProfileFiles,
    before_key: Option<&str>,
    after_key: &str,
    last_provider: Option<&str>,
    applied_entry: Option<&[u8]>,
) -> Result<ProfileFiles, ProfileError> {
    let mut out = live.clone();
    let raw = file(live, GATEWAY)?;
    if let Some(bytes) = raw {
        let now = object(Some(bytes), GATEWAY)?;
        let first = object(file(before, GATEWAY)?, GATEWAY)?;
        let second = object(file(after, GATEWAY)?, GATEWAY)?;
        let token = now
            .get("inferenceGatewayApiKey")
            .and_then(Value::as_str)
            .ok_or(ProfileError::Conflict(GATEWAY))?;
        let from_first = same_gateway(&now, &first);
        let from_second = same_gateway(&now, &second);
        if before_key == Some(token) || after_key == token {
            if !(from_first && before_key == Some(token) || from_second && after_key == token) {
                return Err(ProfileError::Conflict(GATEWAY));
            }
        } else if !from_first && !from_second {
            return Err(ProfileError::Conflict(GATEWAY));
        }
    } else if file(before, GATEWAY)?.is_some()
        && file(after, GATEWAY)?.is_some()
        && file(baseline, GATEWAY)?.is_some()
    {
        return Err(ProfileError::Conflict(GATEWAY));
    }
    let restored = inactive_gateway(baseline, raw, last_provider, &[before_key, Some(after_key)])?;
    let keep_gateway = restored.is_some();
    out.insert(GATEWAY.into(), restored);
    for (path, selector) in [(DESKTOP, "deploymentMode"), (META, "appliedId")] {
        let saved = file(baseline, path)?;
        let official = object(saved, path)?;
        let first = object(file(before, path)?, path)?;
        let second = object(file(after, path)?, path)?;
        let mut now = object(file(live, path)?, path)?;
        let known = if now.get(selector) == first.get(selector) {
            &first
        } else {
            &second
        };
        merge_field(&mut now, selector, &official, known, path)?;
        if path == META {
            let reference = entries(&second)?;
            let expected = reference
                .iter()
                .find(|v| managed(v))
                .ok_or(ProfileError::Conflict(META))?;
            let mut list = entries(&now)?;
            let mut records = list.iter().filter(|v| managed(v));
            let record = records.next();
            if records.next().is_some() || record.is_some_and(|r| r != expected) {
                return Err(ProfileError::Conflict(META));
            }
            if keep_gateway && record.is_none() {
                list.push(expected.clone());
            } else if !keep_gateway {
                list.retain(|v| !managed(v));
            }
            if list.is_empty() && !official.contains_key("entries") {
                now.remove("entries");
            } else {
                now.insert("entries".into(), list.into());
            }
        }
        store_restored(&mut out, path, saved, &official, &now);
    }
    validate_official_with_entry(Client::ClaudeDesktop, &out, applied_entry)?;
    Ok(out)
}

fn desktop_official(
    out: &mut ProfileFiles,
    saved: &ProfileFiles,
    applied: &ProfileFiles,
    original_key: Option<&str>,
    last_provider: Option<&str>,
) -> Result<(), ProfileError> {
    let now = file(out, GATEWAY)?;
    let expected_gateway = file(applied, GATEWAY)?;
    let actual = object(now, GATEWAY)?;
    let expected = object(expected_gateway, GATEWAY)?;
    if now != expected_gateway && !same_gateway(&actual, &expected) {
        return Err(ProfileError::Conflict(GATEWAY));
    }
    let token = "inferenceGatewayApiKey";
    let known = original_key.or_else(|| expected.get(token).and_then(Value::as_str));
    let restored = inactive_gateway(saved, now, last_provider, &[known])?;
    let keep_gateway = restored.is_some();
    out.insert(GATEWAY.into(), restored);
    for (path, selector) in [(META, "appliedId"), (DESKTOP, "deploymentMode")] {
        let prior = file(saved, path)?;
        let current = file(out, path)?;
        let expected = file(applied, path)?;
        let old = object(prior, path)?;
        let prior_stale_3p =
            path == DESKTOP && old.get(selector).and_then(Value::as_str) == Some("3p");
        // A legacy receipt may also contain user-added MCP entries. Let
        // store_restored decide byte equivalence after merging the selector.
        if path == DESKTOP && !prior_stale_3p && current == prior {
            out.insert(path.into(), prior.map(<[u8]>::to_vec));
            continue;
        }
        if current.is_none() {
            return Err(ProfileError::Conflict(path));
        }
        let after = object(expected, path)?;
        let mut obj = object(current, path)?;
        merge_field(&mut obj, selector, &old, &after, path)?;
        if prior_stale_3p {
            obj.insert(selector.into(), "1p".into());
        }
        if path == META {
            let mut active = entries(&obj)?;
            let expected_entries = entries(&after)?;
            let mut ours = active.iter().filter(|v| managed(v));
            if ours.next() != expected_entries.iter().find(|v| managed(v)) || ours.next().is_some()
            {
                return Err(ProfileError::Conflict(META));
            }
            if !keep_gateway {
                active.retain(|entry| !managed(entry));
                if obj.get("appliedId").and_then(Value::as_str) == Some(ID) {
                    obj.remove("appliedId");
                }
                if active.is_empty() && !old.contains_key("entries") {
                    obj.remove("entries");
                } else {
                    obj.insert("entries".into(), active.into());
                }
            }
        }
        store_restored(out, path, prior, &old, &obj);
    }
    Ok(())
}

fn has_desktop_third_party_keys(obj: &Object) -> bool {
    obj.keys().any(|key| {
        let lower = key.to_ascii_lowercase();
        lower.starts_with("inference") || lower.contains("gateway") || lower.contains("apikey")
    })
}

fn is_official_desktop_entry(bytes: Option<&[u8]>) -> Result<bool, ProfileError> {
    let Some(bytes) = bytes else {
        return Ok(false);
    };
    let entry = object(Some(bytes), DESKTOP)?;
    match entry.get("deploymentMode").map(Value::as_str) {
        Some(Some("1p")) => return Ok(true),
        None | Some(Some("any")) => {}
        _ => return Ok(false),
    }
    // Stock Claude Desktop creates an empty `{}` "Default" entry in `configLibrary/`.
    // Treat it as official only when it contains zero third-party inference routing keys.
    Ok(!has_desktop_third_party_keys(&entry))
}

fn check_desktop_mode(
    settings: &Object,
    meta: &Object,
    applied_entry: Option<&[u8]>,
) -> Result<(), ProfileError> {
    match settings.get("deploymentMode").map(Value::as_str) {
        Some(Some("1p")) => Ok(()),
        None | Some(Some("any")) => {
            let applied_empty = meta
                .get("appliedId")
                .is_none_or(|v| v.is_null() || v.as_str() == Some(""));
            if applied_empty || is_official_desktop_entry(applied_entry)? {
                Ok(())
            } else {
                Err(ProfileError::Conflict(DESKTOP))
            }
        }
        Some(Some("3p")) => {
            // Claude Desktop can persist `"deploymentMode": "3p"` in `claude_desktop_config.json`
            // while `configLibrary/_meta.json` still points to the stock empty `{}` "Default"
            // entry (or has no appliedId) with zero third-party routing keys. Allow CCA to adopt
            // it while still failing closed whenever an external 3P entry or dangling appliedId exists.
            let applied_empty = meta
                .get("appliedId")
                .is_none_or(|v| v.is_null() || v.as_str() == Some(""));
            if !has_desktop_third_party_keys(settings)
                && (applied_empty || is_official_desktop_entry(applied_entry)?)
            {
                Ok(())
            } else {
                Err(ProfileError::Conflict(DESKTOP))
            }
        }
        _ => Err(ProfileError::Conflict(DESKTOP)),
    }
}

fn has_api_route(settings: &Object, vars: &Object) -> bool {
    settings.contains_key("apiKeyHelper")
        || [
            "ANTHROPIC_AUTH_TOKEN",
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_BASE_URL",
        ]
        .iter()
        .any(|k| vars.contains_key(*k))
}

pub(super) fn validate_official_with_entry(
    client: Client,
    current: &ProfileFiles,
    applied_entry: Option<&[u8]>,
) -> Result<(), ProfileError> {
    match client {
        Client::ClaudeCode => {
            let settings = object(file(current, SETTINGS)?, SETTINGS)?;
            let vars = env(&settings)?;
            check_code_routing(&vars)?;
            if settings
                .get("forceLoginMethod")
                .is_some_and(|v| v.as_str() != Some("claudeai"))
                || has_api_route(&settings, &vars)
            {
                return Err(ProfileError::Conflict(SETTINGS));
            }
            Ok(())
        }
        Client::ClaudeDesktop => check_desktop_mode(
            &object(file(current, DESKTOP)?, DESKTOP)?,
            &object(file(current, META)?, META)?,
            applied_entry,
        ),
        Client::Codex | Client::Antigravity => unreachable!(),
    }
}

pub(super) fn official(
    client: Client,
    current: &ProfileFiles,
    saved: &ProfileFiles,
    applied: &ProfileFiles,
    key: Option<&str>,
    last_provider: Option<&str>,
    applied_entry: Option<&[u8]>,
) -> Result<ProfileFiles, ProfileError> {
    let mut out = current.clone();
    match client {
        Client::ClaudeCode => code_official(&mut out, saved, applied)?,
        Client::ClaudeDesktop => desktop_official(&mut out, saved, applied, key, last_provider)?,
        Client::Codex | Client::Antigravity => unreachable!(),
    }
    validate_official_with_entry(client, &out, applied_entry)?;
    Ok(out)
}

#[test]
fn readonly_claude_route_ignores_host_timestamps_but_not_controls() {
    let mut source = ProfileFiles::from([
        (
            DESKTOP.into(),
            Some(json!({"deploymentMode":"3p"}).to_string().into_bytes()),
        ),
        (
            META.into(),
            Some(
                json!({"appliedId":ID,"entries":[{"id":ID,"name":"Example"}]})
                    .to_string()
                    .into_bytes(),
            ),
        ),
    ]);
    let base = json!({"inferenceProvider":"gateway","deploymentMode":"3p","inferenceCredentialKind":"static",
        "inferenceGatewayAuthScheme":"bearer","inferenceGatewayBaseUrl":"https://example.invalid/v1","inferenceGatewayApiKey":"test-only"});
    for (name, value, valid) in [
        ("updatedAt", json!("2026-12-28T08:00:00Z"), true),
        ("updatedAt", json!(1730010100), true),
        ("updatedAt", json!({"proxy":"bad"}), false),
        ("inferenceGatewayHeaders", json!({}), false),
        ("proxy", json!("x"), false),
        ("auth", json!(true), false),
    ] {
        let mut obj = base.clone();
        obj[name] = value;
        source.insert(GATEWAY.into(), Some(obj.to_string().into_bytes()));
        let before = source.clone();
        assert_eq!(
            desktop_probe_route(&source).unwrap().is_some(),
            valid,
            "{name}"
        );
        assert!(source == before);
        assert!(!same_gateway(
            obj.as_object().unwrap(),
            base.as_object().unwrap()
        ));
    }
}
