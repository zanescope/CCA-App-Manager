use super::*;
use serde_json::{json, Value};

fn empty(client: Client) -> ProfileFiles {
    paths(client)
        .iter()
        .map(|name| (name.to_string(), None))
        .collect()
}

fn profile() -> ProviderProfile {
    ProviderProfile {
        base_url: "https://gateway.example.test/v1/".into(),
        model: "primary".into(),
        sonnet_model: Some("sonnet[1m]".into()),
        opus_model: Some("opus".into()),
        haiku_model: None,
        subagent_model: None,
        wire_protocol: None,
        context_window: None,
    }
}

fn put(files: &mut ProfileFiles, name: &str, bytes: &[u8]) {
    files.insert(name.into(), Some(bytes.to_vec()));
}

fn json_at(files: &ProfileFiles, path: &str) -> Value {
    serde_json::from_slice(files[path].as_ref().unwrap()).unwrap()
}

const TOKEN: &str = "synthetic-fixture-key";

#[test]
fn codex_named_preference_profiles_and_known_subscription_auth_are_distinguished_from_routing_overrides(
) {
    let mut current = empty(Client::Codex);
    put(
        &mut current,
        "auth.json",
        br#"{"auth_mode":"chatgptAuthTokens","tokens":{"access_token":"fixture"}}"#,
    );
    put(
        &mut current,
        "config.toml",
        b"profile='personal'\n[profiles.personal]\napproval_policy='on-request'\n",
    );
    let active = provider(Client::Codex, &current, &profile(), TOKEN).unwrap();
    assert_eq!(
        official(Client::Codex, &active, &current, &active).unwrap(),
        current
    );
    put(
        &mut current,
        "config.toml",
        b"profile='personal'\n[profiles.personal]\nmodel_provider='other'\n",
    );
    assert!(validate_official(Client::Codex, &current).is_err());
    current.insert("config.toml".into(), None);
    put(
        &mut current,
        "auth.json",
        br#"{"tokens":{"access_token":"fixture"},"personal_access_token":"external"}"#,
    );
    assert!(validate_official(Client::Codex, &current).is_err());
}

#[test]
fn inactive_desktop_leaves_no_plaintext_when_the_gateway_was_never_launched() {
    let original = empty(Client::ClaudeDesktop);
    let active = provider(Client::ClaudeDesktop, &original, &profile(), TOKEN).unwrap();
    let official =
        official_with_key(Client::ClaudeDesktop, &active, &original, &active, TOKEN).unwrap();
    assert_eq!(official, original);
    let again = provider_with_previous(
        Client::ClaudeDesktop,
        &official,
        &profile(),
        TOKEN,
        Some((&active, TOKEN)),
    )
    .unwrap();
    assert_eq!(again, active);
}

#[test]
fn claude_code_round_trip_preserves_native_model_preference() {
    let mut saved = empty(Client::ClaudeCode);
    put(
        &mut saved,
        claude::SETTINGS,
        br#"{ "model": "opus", "env": {"ANTHROPIC_DEFAULT_HAIKU_MODEL":"official-haiku"} }"#,
    );
    let active = provider(Client::ClaudeCode, &saved, &profile(), TOKEN).unwrap();
    assert_eq!(
        official(Client::ClaudeCode, &active, &saved, &active).unwrap(),
        saved
    );
}

#[test]
fn official_noop_verifies_effective_local_routing_for_each_client() {
    for client in [
        Client::Codex,
        Client::ClaudeCode,
        Client::ClaudeDesktop,
        Client::Antigravity,
    ] {
        let original = empty(client);
        validate_official(client, &original).unwrap();
        let active = provider(client, &original, &profile(), TOKEN).unwrap();
        assert!(matches!(
            validate_official(client, &active),
            Err(ProfileError::Conflict(_))
        ));
        validate_official(
            client,
            &official(client, &active, &original, &active).unwrap(),
        )
        .unwrap();
    }
    let mut unmanaged = empty(Client::ClaudeCode);
    put(
        &mut unmanaged,
        claude::SETTINGS,
        br#"{"env":{"CLAUDE_CODE_USE_BEDROCK":"1"}} "#,
    );
    assert!(validate_official(Client::ClaudeCode, &unmanaged).is_err());
    let mut unmanaged = empty(Client::Codex);
    put(
        &mut unmanaged,
        "auth.json",
        br#"{"OPENAI_API_KEY":"fixture"}"#,
    );
    assert!(validate_official(Client::Codex, &unmanaged).is_err());
}

#[test]
fn codex_preserves_live_toml_edits_and_rotated_oauth_but_rejects_ambiguous_updates() {
    let mut before = empty(Client::Codex);
    put(
        &mut before,
        "config.toml",
        b"model_provider='openai'\nmodel='official'\n[features]\nvoice = true # chosen\n",
    );
    let after = provider(Client::Codex, &before, &profile(), TOKEN).unwrap();
    let mut live = after.clone();
    let config = std::str::from_utf8(after["config.toml"].as_ref().unwrap())
        .unwrap()
        .replace("voice = true", "voice = false");
    put(&mut live, "config.toml", config.as_bytes());
    const NEW_AUTH:&[u8]=br#"{"auth_mode":"chatgpt","tokens":{"access_token":"test-new","future":"keep"},"last_refresh":"test"}"#;
    put(&mut live, "auth.json", NEW_AUTH);
    let restored = official(Client::Codex, &live, &before, &after).unwrap();
    assert_eq!(restored["auth.json"].as_deref(), Some(NEW_AUTH));
    let restored = std::str::from_utf8(restored["config.toml"].as_ref().unwrap()).unwrap();
    assert!(restored.contains("voice = false # chosen"));
    assert!(restored.contains("model='official'"));
    assert!(!restored.contains(CODEX_PROVIDER_ID));
    put(&mut live, "auth.json", br#"{"unknown":"test-secret"}"#);
    let err = official(Client::Codex, &live, &before, &after).unwrap_err();
    assert!(!err.to_string().contains("test-secret"));
    let mut live = after.clone();
    let cfg = config
        .replace("model = \"primary\"", "model = \"gpt-6.3-astra\"")
        .replace("model=\"primary\"", "model=\"gpt-6.3-astra\"");
    assert_ne!(cfg, config);
    put(&mut live, "config.toml", cfg.as_bytes());
    let restored_after_model_pick = official(Client::Codex, &live, &before, &after).unwrap();
    let restored_text =
        std::str::from_utf8(restored_after_model_pick["config.toml"].as_ref().unwrap()).unwrap();
    assert!(restored_text.contains("model='official'"));
    assert!(!restored_text.contains(CODEX_PROVIDER_ID));
    let mut foreign_provider = after.clone();
    let foreign_cfg = config
        .replace(
            "model_provider = \"cca_managed\"",
            "model_provider = \"other\"",
        )
        .replace("model_provider=\"cca_managed\"", "model_provider=\"other\"")
        .replace("model_provider='cca_managed'", "model_provider='other'");
    assert_ne!(foreign_cfg, config);
    put(&mut foreign_provider, "config.toml", foreign_cfg.as_bytes());
    assert!(matches!(
        official(Client::Codex, &foreign_provider, &before, &after),
        Err(ProfileError::Conflict(_))
    ));
}

#[test]
fn codex_restores_missing_auth_and_config_without_creating_empty_files() {
    let missing = empty(Client::Codex);
    let active = provider(Client::Codex, &missing, &profile(), TOKEN).unwrap();
    assert_eq!(
        official(Client::Codex, &active, &missing, &active).unwrap(),
        missing
    );
    let mut before = missing;
    put(
        &mut before,
        "auth.json",
        br#"{"tokens":{"refresh_token":"test"},"unknown":{"hello":1}}"#,
    );
    let active = provider(Client::Codex, &before, &profile(), TOKEN).unwrap();
    let mut live = active.clone();
    live.insert("auth.json".into(), None);
    assert_eq!(
        official(Client::Codex, &live, &before, &active).unwrap(),
        before
    );
}

#[test]
fn codex_rejects_foreign_or_ambiguous_history_baselines() {
    for content in [
        "model_provider='other'",
        "[model_providers.cca_managed]\nname='foreign'",
        "openai_base_url='https://foreign.example.test'",
        "model_providers = { openai = { name='custom' } }",
    ] {
        let mut before = empty(Client::Codex);
        put(&mut before, "config.toml", content.as_bytes());
        assert!(official_history_provider(&before).is_err());
        assert!(provider(Client::Codex, &before, &profile(), TOKEN).is_err());
    }
}

#[test]
fn codex_supports_existing_inline_provider_tables() {
    let mut saved = empty(Client::Codex);
    put(
        &mut saved,
        "config.toml",
        b"model_providers = { other = { name = 'other' } } # custom\n",
    );
    let active = provider(Client::Codex, &saved, &profile(), TOKEN).unwrap();
    let config = std::str::from_utf8(active["config.toml"].as_ref().unwrap()).unwrap();
    let parsed = config.parse::<toml_edit::DocumentMut>().unwrap();
    assert_eq!(
        parsed["model_providers"][CODEX_PROVIDER_ID]["experimental_bearer_token"].as_str(),
        Some(TOKEN)
    );
    assert!(config.contains("# custom"));
    assert_eq!(
        official(Client::Codex, &active, &saved, &active).unwrap(),
        saved
    );
}

#[test]
fn codex_context_window_only_rejects_a_selected_override_when_managing_the_budget() {
    let mut explicit = profile();
    explicit.context_window = Some(1_000_000);
    for key in ["model_context_window", "model_auto_compact_token_limit"] {
        let mut current = empty(Client::Codex);
        let config = format!("profile='personal'\n[profiles.personal]\n{key}=256000\n");
        put(&mut current, "config.toml", config.as_bytes());
        assert!(matches!(
            provider(Client::Codex, &current, &explicit, TOKEN),
            Err(ProfileError::Conflict("config.toml"))
        ));
        let active = provider(Client::Codex, &current, &profile(), TOKEN).unwrap();
        assert_eq!(
            official(Client::Codex, &active, &current, &active).unwrap(),
            current
        );
        put(
            &mut current,
            "config.toml",
            format!("[profiles.other]\n{key}=256000\n").as_bytes(),
        );
        let active = provider(Client::Codex, &current, &explicit, TOKEN).unwrap();
        assert_eq!(
            official(Client::Codex, &active, &current, &active).unwrap(),
            current
        );
    }
}

#[test]
fn codex_official_restores_only_managed_context_after_a_live_window_change() {
    let mut saved = empty(Client::Codex);
    put(
        &mut saved,
        "config.toml",
        b"model_context_window = 272000 # original\n",
    );
    let mut route = profile();
    route.context_window = Some(1_000_000);
    let active = provider(Client::Codex, &saved, &route, TOKEN).unwrap();
    let original = std::str::from_utf8(active["config.toml"].as_ref().unwrap()).unwrap();
    let mut live = active.clone();
    let changed = original
        .replace("1000000", "512000")
        .replace("900000", "480000");
    assert!(changed.contains("512000") && changed.contains("480000"));
    let changed = format!("{changed}\n[mcp_servers.user]\ncommand = 'preserved'\n");
    put(&mut live, "config.toml", changed.as_bytes());
    let result = official(Client::Codex, &live, &saved, &active).unwrap();
    let restored = std::str::from_utf8(result["config.toml"].as_ref().unwrap()).unwrap();
    assert!(restored.contains("272000 # original"));
    assert!(!restored.contains("model_auto_compact_token_limit"));
    assert!(restored.contains("command = 'preserved'"));
    for invalid in [
        changed.replace("512000", "'invalid'"),
        changed.replace("512000", "-1"),
        changed.replace("512000", "4294967296"),
        changed.replace("cca_managed", "unmanaged"),
    ] {
        put(&mut live, "config.toml", invalid.as_bytes());
        assert!(official(Client::Codex, &live, &saved, &active).is_err());
    }
}

#[test]
fn codex_context_window_writes_top_level_keys_restores_baseline_and_preserves_manual_edits() {
    // 1. Writing 1M context window places root keys before any section headers and restores cleanly
    let mut saved = empty(Client::Codex);
    put(
        &mut saved,
        "config.toml",
        b"[desktop]\nlocaleOverride = \"zh-CN\"\n",
    );
    let mut p_1m = profile();
    p_1m.context_window = Some(1_000_000);
    let active = provider(Client::Codex, &saved, &p_1m, TOKEN).unwrap();
    let config = std::str::from_utf8(active["config.toml"].as_ref().unwrap()).unwrap();
    let desktop_pos = config.find("[desktop]").unwrap();
    let window_pos = config.find("model_context_window").unwrap();
    let compact_pos = config.find("model_auto_compact_token_limit").unwrap();
    assert!(window_pos < desktop_pos && compact_pos < desktop_pos);
    let parsed = config.parse::<toml_edit::DocumentMut>().unwrap();
    assert_eq!(parsed["model_context_window"].as_integer(), Some(1_000_000));
    assert_eq!(
        parsed["model_auto_compact_token_limit"].as_integer(),
        Some(900_000)
    );

    // Live edit to unrelated table while on 1M provider still removes our context keys on restore
    let mut live = active.clone();
    put(
        &mut live,
        "config.toml",
        format!("{config}\n[features]\nvoice = true\n").as_bytes(),
    );
    let restored = official(Client::Codex, &live, &saved, &active).unwrap();
    let restored_str = std::str::from_utf8(restored["config.toml"].as_ref().unwrap()).unwrap();
    let restored_doc = restored_str.parse::<toml_edit::DocumentMut>().unwrap();
    assert!(restored_doc.get("model_context_window").is_none());
    assert!(restored_doc.get("model_auto_compact_token_limit").is_none());
    assert_eq!(
        restored_doc["desktop"]["localeOverride"].as_str(),
        Some("zh-CN")
    );
    assert_eq!(restored_doc["features"]["voice"].as_bool(), Some(true));

    // 2. Existing official context window with comment is restored verbatim
    let mut saved_with_ctx = empty(Client::Codex);
    put(
        &mut saved_with_ctx,
        "config.toml",
        b"model_context_window = 272000 # user baseline\n",
    );
    let active_ctx = provider(Client::Codex, &saved_with_ctx, &p_1m, TOKEN).unwrap();
    let mut live_ctx = active_ctx.clone();
    let edited_model = std::str::from_utf8(active_ctx["config.toml"].as_ref().unwrap())
        .unwrap()
        .replace("model = \"primary\"", "model = \"gpt-6.3-astra\"");
    put(&mut live_ctx, "config.toml", edited_model.as_bytes());
    let restored_ctx = official(Client::Codex, &live_ctx, &saved_with_ctx, &active_ctx).unwrap();
    let restored_ctx_str =
        std::str::from_utf8(restored_ctx["config.toml"].as_ref().unwrap()).unwrap();
    assert!(restored_ctx_str.contains("model_context_window = 272000 # user baseline"));
    assert!(!restored_ctx_str.contains("model_auto_compact_token_limit"));

    // 3. When profile leaves context_window unset (None), manual user edit on live config is preserved
    let default_active = provider(Client::Codex, &saved, &profile(), TOKEN).unwrap();
    let mut manual_live = default_active.clone();
    let manual_cfg = format!(
        "model_context_window = 500000\n{}",
        std::str::from_utf8(default_active["config.toml"].as_ref().unwrap()).unwrap()
    );
    put(&mut manual_live, "config.toml", manual_cfg.as_bytes());
    let manual_restored = official(Client::Codex, &manual_live, &saved, &default_active).unwrap();
    let manual_doc = std::str::from_utf8(manual_restored["config.toml"].as_ref().unwrap())
        .unwrap()
        .parse::<toml_edit::DocumentMut>()
        .unwrap();
    assert_eq!(
        manual_doc["model_context_window"].as_integer(),
        Some(500_000)
    );

    // 4. Out-of-range context_window values are rejected
    for bad in [0, 4095, 10_000_001] {
        let mut invalid = profile();
        invalid.context_window = Some(bad);
        assert!(provider(Client::Codex, &saved, &invalid, TOKEN).is_err());
    }
}

#[test]
fn desktop_switches_native_selectors_preserves_other_entries_and_resumes_encrypted_key() {
    let mut saved = empty(Client::ClaudeDesktop);
    put(
        &mut saved,
        claude::DESKTOP,
        br#"{ "deploymentMode": "1p", "theme":"dark" }"#,
    );
    put(
        &mut saved,
        claude::META,
        br#"{"appliedId":"other","entries":[{"id":"other","name":"user"}]}"#,
    );
    let active = provider(Client::ClaudeDesktop, &saved, &profile(), TOKEN).unwrap();
    let gw = json_at(&active, claude::GATEWAY);
    assert_eq!(
        gw["inferenceGatewayBaseUrl"],
        "https://gateway.example.test"
    );
    assert_eq!(gw["inferenceGatewayApiKey"], TOKEN);
    assert_eq!(gw["deploymentMode"], "3p");
    assert_eq!(
        gw["inferenceModels"],
        json!([{"name":"primary"},{"name":"sonnet","supports1m":true},{"name":"opus"}])
    );
    assert_eq!(json_at(&active, claude::DESKTOP)["deploymentMode"], "3p");
    let mut live = active.clone();
    let mut native = gw;
    native["inferenceGatewayApiKey"] = "opaque-os-ciphertext".into();
    put(
        &mut live,
        claude::GATEWAY,
        &serde_json::to_vec(&native).unwrap(),
    );
    let mut index = json_at(&live, claude::META);
    index["entries"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"new-user-entry","name":"new"}));
    put(
        &mut live,
        claude::META,
        &serde_json::to_vec(&index).unwrap(),
    );
    let inactive = official(Client::ClaudeDesktop, &live, &saved, &active).unwrap();
    assert_eq!(inactive[claude::DESKTOP], saved[claude::DESKTOP]);
    assert_eq!(inactive[claude::GATEWAY], live[claude::GATEWAY]);
    let meta = json_at(&inactive, claude::META);
    assert_eq!(meta["appliedId"], "other");
    assert_eq!(meta["entries"][2]["id"], "new-user-entry");
    assert!(provider(Client::ClaudeDesktop, &inactive, &profile(), TOKEN).is_err());
    let next = provider_with_previous(
        Client::ClaudeDesktop,
        &inactive,
        &profile(),
        TOKEN,
        Some((&active, TOKEN)),
    )
    .unwrap();
    assert_eq!(
        json_at(&next, claude::GATEWAY)["inferenceGatewayApiKey"],
        TOKEN
    );
    let off_again =
        official_with_key(Client::ClaudeDesktop, &next, &inactive, &next, TOKEN).unwrap();
    assert_eq!(off_again[claude::GATEWAY], live[claude::GATEWAY]);
    let third = provider_with_previous(
        Client::ClaudeDesktop,
        &off_again,
        &profile(),
        TOKEN,
        Some((&next, TOKEN)),
    )
    .unwrap();
    assert_eq!(
        json_at(&third, claude::GATEWAY)["inferenceGatewayApiKey"],
        TOKEN
    );
    let rotated = provider_with_previous(
        Client::ClaudeDesktop,
        &off_again,
        &profile(),
        "fixture-new-key",
        Some((&next, TOKEN)),
    )
    .unwrap();
    assert_eq!(
        json_at(&rotated, claude::GATEWAY)["inferenceGatewayApiKey"],
        "fixture-new-key"
    );
}

#[test]
fn desktop_foreign_uuid_or_concurrent_selector_change_blocks_the_plan() {
    let saved = empty(Client::ClaudeDesktop);
    let active = provider(Client::ClaudeDesktop, &saved, &profile(), TOKEN).unwrap();
    let mut collision = saved.clone();
    put(&mut collision, claude::GATEWAY, b"{}");
    assert!(provider(Client::ClaudeDesktop, &collision, &profile(), TOKEN).is_err());
    let mut live = active.clone();
    let mut selected = json_at(&live, claude::META);
    selected["appliedId"] = "other".into();
    put(
        &mut live,
        claude::META,
        &serde_json::to_vec(&selected).unwrap(),
    );
    assert!(matches!(
        official(Client::ClaudeDesktop, &live, &saved, &active),
        Err(ProfileError::Conflict(_))
    ));
}

#[test]
fn desktop_restores_last_opaque_provider_copy_to_inactive_slot_only_when_no_official_preimage_exists(
) {
    let client = Client::ClaudeDesktop;
    let original = empty(client);
    let api = provider(client, &original, &profile(), TOKEN).unwrap();
    let mut backup = json_at(&api, claude::GATEWAY);
    backup["inferenceGatewayApiKey"] = "older-native-opaque".into();
    let bytes = serde_json::to_string(&backup).unwrap();
    let inactive = restore(
        client,
        &api,
        &original,
        &api,
        RestoreContext {
            key: Some(TOKEN),
            last_provider: Some(&bytes),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(inactive[claude::GATEWAY].as_deref(), Some(bytes.as_bytes()));
    validate_official(client, &inactive).unwrap();
    let restarted =
        provider_with_previous(client, &inactive, &profile(), TOKEN, Some((&api, TOKEN))).unwrap();
    assert_eq!(
        json_at(&restarted, claude::GATEWAY)["inferenceGatewayApiKey"],
        TOKEN
    );
}

#[test]
fn claude_code_rejects_concurrent_credential_overrides_and_preserves_absent_baseline() {
    let saved = empty(Client::ClaudeCode);
    let active = provider(Client::ClaudeCode, &saved, &profile(), TOKEN).unwrap();
    assert_eq!(
        official(Client::ClaudeCode, &active, &saved, &active).unwrap(),
        saved
    );
    for name in [
        "ANTHROPIC_AUTH_TOKEN",
        "ANTHROPIC_API_KEY",
        "ANTHROPIC_BASE_URL",
    ] {
        let mut live = active.clone();
        let mut settings = json_at(&live, claude::SETTINGS);
        settings["env"][name] = "external".into();
        put(
            &mut live,
            claude::SETTINGS,
            &serde_json::to_vec(&settings).unwrap(),
        );
        assert!(matches!(
            official(Client::ClaudeCode, &live, &saved, &active),
            Err(ProfileError::Conflict(_))
        ));
    }
}

#[test]
fn codex_round_trip_exact_bytes_comments_and_oauth() {
    let mut before = empty(Client::Codex);
    put(&mut before,"config.toml",b"# retain\r\nmodel = 'official-model' # inline\r\n[model_providers.other]\r\nname = 'other'\r\n");
    put(
        &mut before,
        "auth.json",
        br#"{ "tokens" : { "refresh_token": "synthetic-login" }, "future": [1,2] }"#,
    );
    let after = provider(Client::Codex, &before, &profile(), TOKEN).unwrap();
    let text = std::str::from_utf8(after["config.toml"].as_ref().unwrap()).unwrap();
    for required in [
        "# retain\r\n",
        "# inline\r\n",
        "name = 'other'\r\n",
        "https://gateway.example.test/v1",
        "requires_openai_auth = false",
        "wire_api = \"responses\"",
    ] {
        assert!(text.contains(required), "missing {required:?}");
    }
    assert_eq!(after["auth.json"], before["auth.json"]);
    assert_eq!(
        official(Client::Codex, &after, &before, &after).unwrap(),
        before
    );
}

#[test]
fn claude_code_official_removes_stale_api_only_fields_and_preserves_live_edits() {
    let mut before = empty(Client::ClaudeCode);
    put(&mut before,claude::SETTINGS,br#"{"apiKeyHelper":"unused-helper","env":{"ANTHROPIC_API_KEY":"fixture","THEME":"old"},"permissions":{"allow":[]},"mcpServers":{"example":{}}}"#);
    let after = provider(Client::ClaudeCode, &before, &profile(), TOKEN).unwrap();
    let mut new = json_at(&after, claude::SETTINGS);
    assert_eq!(
        new["env"]["ANTHROPIC_BASE_URL"],
        "https://gateway.example.test"
    );
    assert_eq!(new["env"]["ANTHROPIC_DEFAULT_SONNET_MODEL"], "sonnet[1m]");
    assert_eq!(new["env"]["ANTHROPIC_DEFAULT_OPUS_MODEL"], "opus");
    assert_eq!(new["env"]["ANTHROPIC_DEFAULT_HAIKU_MODEL"], "primary");
    assert_eq!(new["env"]["CLAUDE_CODE_SUBAGENT_MODEL"], "primary");
    assert!(!new["env"]
        .as_object()
        .unwrap()
        .contains_key("ANTHROPIC_API_KEY"));
    assert!(new.get("apiKeyHelper").is_none());
    new["env"]["THEME"] = "new".into();
    new["hooks"] = json!({"active":true});
    let mut live = after.clone();
    put(
        &mut live,
        claude::SETTINGS,
        &serde_json::to_vec(&new).unwrap(),
    );
    let result = official(Client::ClaudeCode, &live, &before, &after).unwrap();
    assert_eq!(
        json_at(&result, claude::SETTINGS),
        json!({"env":{"THEME":"new"},"hooks":{"active":true},"mcpServers":{"example":{}},"permissions":{"allow":[]}})
    );
}

#[test]
fn antigravity_roundtrip_normalizes_protocols_and_preserves_live_plugins() {
    // 1. Fresh install (no config.json) -> OpenAI gateway (bare host normalized to /v1)
    let before = empty(Client::Antigravity);
    let mut p = profile();
    p.base_url = "https://gateway.example.test/".into();
    p.model = "claude-sonnet-4-5".into();
    p.wire_protocol = Some("openai".into());
    let after = provider(Client::Antigravity, &before, &p, TOKEN).unwrap();
    let mut live_json = json_at(&after, antigravity::CONFIG);
    assert_eq!(live_json["gateway"]["enabled"], true);
    assert_eq!(
        live_json["gateway"]["url"],
        "https://gateway.example.test/v1"
    );
    assert_eq!(live_json["gateway"]["wireProtocol"], "openai");
    assert_eq!(live_json["gateway"]["apiKey"], TOKEN);
    assert_eq!(live_json["models"]["defaultModelId"], "claude-sonnet-4-5");
    assert!(live_json["models"].get("list").is_none());

    // Simulate Antigravity seeding `plugins` into config.json while running
    live_json["plugins"] = json!({"my-plugin": {"enabled": true}});
    let mut live = after.clone();
    put(
        &mut live,
        antigravity::CONFIG,
        &serde_json::to_vec(&live_json).unwrap(),
    );
    let restored = official(Client::Antigravity, &live, &before, &after).unwrap();
    assert_eq!(
        json_at(&restored, antigravity::CONFIG),
        json!({"plugins": {"my-plugin": {"enabled": true}}})
    );

    // 2. GenAI protocol strips /v1beta suffix and removes stale inline models.list
    let mut with_unmanaged = empty(Client::Antigravity);
    put(
        &mut with_unmanaged,
        antigravity::CONFIG,
        br#"{"plugins":{"p1":{"enabled":true}},"gateway":{"enabled":true,"url":"https://old.example.test","apiKey":"old"},"models":{"list":[{"modelId":"stale"}]}}"#,
    );
    assert!(validate_official(Client::Antigravity, &with_unmanaged).is_err());
    let mut gp = profile();
    gp.base_url = "https://gemini.example.test/v1beta/".into();
    gp.model = "gemini-2.5-pro".into();
    gp.wire_protocol = Some("genai".into());
    let genai_after = provider(Client::Antigravity, &with_unmanaged, &gp, TOKEN).unwrap();
    let genai_json = json_at(&genai_after, antigravity::CONFIG);
    assert_eq!(genai_json["gateway"]["url"], "https://gemini.example.test");
    assert_eq!(genai_json["gateway"]["wireProtocol"], "genai");
    assert_eq!(genai_json["models"]["defaultModelId"], "gemini-2.5-pro");
    assert!(genai_json["models"].get("list").is_none());
    assert_eq!(genai_json["plugins"]["p1"]["enabled"], true);

    // Switching back to Official removes the old unmanaged gateway cleanly while keeping plugins
    let clean_official = official(
        Client::Antigravity,
        &genai_after,
        &with_unmanaged,
        &genai_after,
    )
    .unwrap();
    assert_eq!(
        json_at(&clean_official, antigravity::CONFIG),
        json!({"plugins": {"p1": {"enabled": true}}})
    );

    // 3. Invalid wire protocol is rejected
    let mut bad = profile();
    bad.wire_protocol = Some("grpc".into());
    assert!(provider(Client::Antigravity, &before, &bad, TOKEN).is_err());

    // 4. External mutation of gateway conflicts on official restore
    let mut tampered = after.clone();
    let mut tampered_json = json_at(&after, antigravity::CONFIG);
    tampered_json["gateway"]["url"] = "https://other.example.test/v1".into();
    put(
        &mut tampered,
        antigravity::CONFIG,
        &serde_json::to_vec(&tampered_json).unwrap(),
    );
    assert!(matches!(
        official(Client::Antigravity, &tampered, &before, &after),
        Err(ProfileError::Conflict(_))
    ));
}
