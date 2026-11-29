use super::{base_url_without_v1, file, Client, ProfileError, ProfileFiles, ProviderProfile};
use serde_json::{json, Map, Value};

pub(super) const SETTINGS: &str = "settings.json";
pub(super) const DESKTOP: &str = "claude_desktop_config.json";
pub(super) const META: &str = "configLibrary/_meta.json";
const ID: &str = "7dcf4976-a81d-4e4d-9bdc-cd142f5b4f8b";
pub(super) const GATEWAY: &str = "configLibrary/7dcf4976-a81d-4e4d-9bdc-cd142f5b4f8b.json";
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

type Object = Map<String, Value>;
fn object(bytes: Option<&[u8]>, path: &'static str) -> Result<Object, ProfileError> {
    bytes
        .map(|v| serde_json::from_slice(v).map_err(|_| ProfileError::Invalid(path)))
        .transpose()
        .map(Option::unwrap_or_default)
}

fn encode(obj: &Object) -> Vec<u8> {
    let mut bytes = serde_json::to_vec_pretty(obj).expect("serializing a JSON object into memory");
    bytes.push(b'\n');
    bytes
}

fn set(files: &mut ProfileFiles, name: &str, obj: &Object) {
    files.insert(name.into(), Some(encode(obj)));
}

fn merge_field(
    current: &mut Object,
    name: &str,
    old: &Object,
    applied: &Object,
    path: &'static str,
) -> Result<(), ProfileError> {
    if current.get(name) == old.get(name) {
        return Ok(());
    }
    if current.get(name) != applied.get(name) {
        return Err(ProfileError::Conflict(path));
    }
    match old.get(name) {
        Some(v) => {
            current.insert(name.into(), v.clone());
        }
        None => {
            current.remove(name);
        }
    }
    Ok(())
}

fn store_restored(
    out: &mut ProfileFiles,
    path: &'static str,
    original: Option<&[u8]>,
    restored: &Object,
) -> Result<(), ProfileError> {
    if *restored == object(original, path)? {
        out.insert(path.into(), original.map(<[u8]>::to_vec));
    } else {
        set(out, path, restored);
    }
    Ok(())
}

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
    store_restored(out, SETTINGS, prior, &settings)
}

fn models(profile: &ProviderProfile) -> Result<Vec<Value>, ProfileError> {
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

pub(super) fn desktop_provider(
    current: &ProfileFiles,
    profile: &ProviderProfile,
    api_key: &str,
    previous: Option<(&ProfileFiles, &str)>,
) -> Result<ProfileFiles, ProfileError> {
    let mut settings = object(file(current, DESKTOP)?, DESKTOP)?;
    let mut meta = object(file(current, META)?, META)?;
    let mut entries = entries(&meta)?;
    let gateway_now = file(current, GATEWAY)?;
    let mut owned = entries.iter().filter(|v| managed(v));
    let entry = owned.next();
    let previous_gateway = match (gateway_now, entry, previous) {
        (None, None, _) => None,
        (Some(data), Some(record), Some((previous, previous_key))) if owned.next().is_none() => {
            let expected = object(file(previous, GATEWAY)?, GATEWAY)?;
            let old_meta = object(file(previous, META)?, META)?;
            if !same_gateway(&object(Some(data), GATEWAY)?, &expected)
                || !self::entries(&old_meta)?
                    .iter()
                    .any(|v| managed(v) && v == record)
            {
                return Err(ProfileError::Conflict(GATEWAY));
            }
            Some((expected, previous_key))
        }
        _ => return Err(ProfileError::Conflict(GATEWAY)),
    };
    check_desktop_mode(&settings, &meta)?;
    // The applied entry controls inference. The separate 3p preference also covers
    // releases that remember the user's last choice at sign-in.
    let gateway = json!({"inferenceProvider":"gateway","deploymentMode":"3p","inferenceCredentialKind":"static","inferenceGatewayBaseUrl":base_url_without_v1(&profile.base_url),
        "inferenceGatewayApiKey":api_key,"inferenceGatewayAuthScheme":"bearer","inferenceModels":models(profile)?});
    if previous_gateway.is_none() {
        entries.push(json!({"id":ID,"name":"CCA"}));
    }
    meta.insert("entries".into(), entries.into());
    meta.insert("appliedId".into(), ID.into());
    settings.insert("deploymentMode".into(), "3p".into());
    let mut out = current.clone();
    let desired_gateway = gateway.as_object().expect("object literal");
    if !previous_gateway
        .as_ref()
        .is_some_and(|(prior, key)| *key == api_key && same_gateway(desired_gateway, prior))
    {
        set(&mut out, GATEWAY, desired_gateway);
    }
    set(&mut out, META, &meta);
    set(&mut out, DESKTOP, &settings);
    Ok(out)
}

fn desktop_official(
    out: &mut ProfileFiles,
    saved: &ProfileFiles,
    applied: &ProfileFiles,
    original_key: Option<&str>,
) -> Result<(), ProfileError> {
    let now = file(out, GATEWAY)?;
    let expected_gateway = file(applied, GATEWAY)?;
    let actual = object(now, GATEWAY)?;
    let expected = object(expected_gateway, GATEWAY)?;
    if now != expected_gateway && !same_gateway(&actual, &expected) {
        return Err(ProfileError::Conflict(GATEWAY));
    }
    let token = "inferenceGatewayApiKey";
    let remove_gateway = actual.get(token).and_then(Value::as_str)
        == original_key.or_else(|| expected.get(token).and_then(Value::as_str));
    if remove_gateway {
        out.insert(GATEWAY.into(), None);
    }
    for (path, selector) in [(META, "appliedId"), (DESKTOP, "deploymentMode")] {
        let prior = file(saved, path)?;
        let current = file(out, path)?;
        let expected = file(applied, path)?;
        if path == DESKTOP && (current == expected || current == prior) {
            out.insert(path.into(), prior.map(<[u8]>::to_vec));
            continue;
        }
        if current.is_none() {
            return Err(ProfileError::Conflict(path));
        }
        let old = object(prior, path)?;
        let after = object(expected, path)?;
        let mut obj = object(current, path)?;
        merge_field(&mut obj, selector, &old, &after, path)?;
        if path == META {
            let mut active = entries(&obj)?;
            let expected_entries = entries(&after)?;
            let mut ours = active.iter().filter(|v| managed(v));
            if ours.next() != expected_entries.iter().find(|v| managed(v)) || ours.next().is_some()
            {
                return Err(ProfileError::Conflict(META));
            }
            if remove_gateway {
                active.retain(|entry| !managed(entry));
                if active.is_empty() && !old.contains_key("entries") {
                    obj.remove("entries");
                } else {
                    obj.insert("entries".into(), active.into());
                }
            }
        }
        store_restored(out, path, prior, &obj)?;
    }
    Ok(())
}

fn check_desktop_mode(settings: &Object, meta: &Object) -> Result<(), ProfileError> {
    match settings.get("deploymentMode").map(Value::as_str) {
        Some(Some("1p")) => Ok(()),
        None | Some(Some("any"))
            if meta
                .get("appliedId")
                .is_none_or(|v| v.is_null() || v.as_str() == Some("")) =>
        {
            Ok(())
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

pub(super) fn validate_official(
    client: Client,
    current: &ProfileFiles,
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
        ),
        Client::Codex => unreachable!(),
    }
}

pub(super) fn official(
    client: Client,
    current: &ProfileFiles,
    saved: &ProfileFiles,
    applied: &ProfileFiles,
    key: Option<&str>,
) -> Result<ProfileFiles, ProfileError> {
    let mut out = current.clone();
    match client {
        Client::ClaudeCode => code_official(&mut out, saved, applied)?,
        Client::ClaudeDesktop => desktop_official(&mut out, saved, applied, key)?,
        Client::Codex => unreachable!(),
    }
    validate_official(client, &out)?;
    Ok(out)
}
