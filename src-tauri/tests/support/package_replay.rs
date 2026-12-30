//! Test-only bridge to the desktop's production policy constructors.
//! No live app, credential lookup or provider request is needed.
use crate::{connections::ConnectionIpcState, flavor as flavor_schema, AppState};
use std::{env, path::Path, path::PathBuf};
use workbench::{compatibility::RecoveryPlugin, InstallTargetFiles, TargetApp};

#[path = "../../build_support/flavor_config.rs"]
mod flavor_config;
#[path = "../../../tests/package-replay/mod.rs"]
mod matrix;

fn request(
    track: Option<&str>,
    input: Option<&Path>,
    client: Option<&str>,
    configured: bool,
) -> matrix::Result<Option<(&'static str, PathBuf)>> {
    match (track, input) {
        (None, None) if client.is_none() => Ok(None),
        (Some(name), Some(dir)) if dir.is_absolute() => {
            let expected = if configured { "configured" } else { "default" };
            if name != expected {
                return Err("replay track does not match CCA_FLAVOR_CONFIG".into());
            }
            Ok(Some((expected, dir.to_owned())))
        }
        _ => Err("set both CCA_REPLAY_TRACK and an absolute CCA_REPLAY_INPUT".into()),
    }
}

fn verify_embedded(
    compiled: &flavor_config::CompiledFlavor,
    connections: &ConnectionIpcState,
) -> matrix::Result<()> {
    // Compare the private account settings as well as the public presentation.
    // Never put either policy in an assertion message.
    if compiled.public != connections.flavor || compiled.account != connections.account.policy {
        return Err("external configuration or a referenced asset differs from this build".into());
    }
    Ok(())
}

fn verify_inputs(connections: &ConnectionIpcState) -> matrix::Result<bool> {
    let config = env::var_os("CCA_FLAVOR_CONFIG").map(PathBuf::from);
    let logo = env::var_os("CCA_FLAVOR_LOGO_PATH").map(PathBuf::from);
    if config.as_deref() != option_env!("CCA_FLAVOR_CONFIG").map(Path::new)
        || logo.as_deref() != option_env!("CCA_FLAVOR_LOGO_PATH").map(Path::new)
    {
        return Err("configuration path changed since compilation".into());
    }
    let compiled = flavor_config::compile_from_paths(config.as_deref(), logo.as_deref(), |_| {})?;
    verify_embedded(&compiled, connections)?;
    Ok(config.is_some())
}

fn optional_text(key: &str) -> matrix::Result<Option<String>> {
    env::var_os(key)
        .map(|s| s.into_string().map_err(|_| "invalid replay option".into()))
        .transpose()
}

#[test]
fn embedded_policy_and_package_matrix() -> matrix::Result<()> {
    let connections = ConnectionIpcState::production();
    let external = verify_inputs(&connections)?;
    let track = optional_text("CCA_REPLAY_TRACK")?;
    let client = optional_text("CCA_REPLAY_CLIENT")?;
    let input = env::var_os("CCA_REPLAY_INPUT").map(PathBuf::from);
    // Ordinary cargo test runs the embedded input check above, without needing packages.
    if let Some((mode, root)) = request(
        track.as_deref(),
        input.as_deref(),
        client.as_deref(),
        external,
    )? {
        if !cfg!(all(windows, feature = "traditional")) {
            return Err("package replay requires Windows and the traditional feature".into());
        }
        if external {
            if !cfg!(cca_client_portal) || connections.flavor.client_portal.is_none() {
                return Err("this configuration does not enable a desktop portal".into());
            }
        } else if connections.flavor.client_portal.is_some()
            || connections.flavor.flavor_id != workbench::default_flavor_id()
        {
            return Err("expected the built-in desktop policy".into());
        }
        let configure = |coordinator, target: &InstallTargetFiles, app| {
            let state = AppState {
                coordinator,
                process_probe: Box::new(matrix::Isolated),
            };
            let plugin = compiled_plugin(&state, &connections, target, app)?;
            Ok((state.coordinator, plugin))
        };
        matrix::run(
            &root,
            client.as_deref(),
            mode,
            &connections.flavor.flavor_id,
            if external { Some(&configure) } else { None },
        )?;
        verify_inputs(&connections)?;
    }
    Ok(())
}

fn compiled_plugin(
    state: &AppState,
    connections: &ConnectionIpcState,
    target: &InstallTargetFiles,
    app: TargetApp,
) -> matrix::Result<RecoveryPlugin> {
    let addon = super::portal_binary(state, app.as_str(), &target.primary_asar)?;
    let pin = super::pinned_balance_helper(connections, addon)?;
    if let Some((path, digest)) = &pin {
        let bytes = addon.ok_or("missing native payload")?;
        state
            .coordinator
            .validate_portal_native(app.as_str(), &target.primary_asar, bytes)?;
        assert!(workbench::sha256_hex(bytes) == *digest);
        let leaf = format!("portal-{digest}.node");
        assert!(Path::new(path).ends_with(&leaf));
        // Only the isolated copy is published. Never write to the live helper path.
        let isolated = state
            .coordinator
            .shared_state
            .base_dir()
            .join("portal-native")
            .join(leaf);
        super::publish_portal_native(&isolated, bytes)?;
        assert!(workbench::file_sha256_hex(&isolated)? == *digest);
    }
    let portal = connections
        .flavor
        .client_portal
        .as_ref()
        .ok_or("no portal")?;
    let badge = portal.badge_icon_data_url.as_deref().or(connections
        .flavor
        .branding
        .logo_data_url
        .as_deref());
    let action_count =
        |client| crate::portal::plugin_web_actions(&connections.flavor, client).count();
    use crate::portal::PortalClient;
    let expected = match app {
        TargetApp::Codex => {
            let assets =
                crate::codex_sidebar::installation_assets(addon).ok_or("missing sidebar assets")?;
            let policy = crate::codex_sidebar::installation_policy(
                connections,
                workbench::CodexAccountSidebarAction::Install,
                addon,
            )?
            .ok_or("missing sidebar policy")?;
            let value = serde_json::to_value(&policy)?;
            assert!(value["fixture"] == false);
            assert!(value["balanceHelper"] == serde_json::to_value(&pin)?);
            assert!(value["brandName"] == portal.display_name.trim());
            assert!(value["badgeIconDataUrl"] == serde_json::to_value(badge)?);
            assert_eq!(
                value["webActions"].as_array().map_or(0, Vec::len),
                action_count(PortalClient::Codex)
                    + usize::from(connections.account.policy.homepage.is_some())
            );
            assert!(!value["windowsMenu"].as_bool().unwrap_or_default());
            assert!(value["routeSwitch"].is_object() && assets.route_switch.is_some());
            assert!(value["validation"].is_string());
            assert_eq!(
                value["balance"].is_string(),
                connections
                    .account
                    .policy
                    .codex_in_process_balance
                    .is_some()
                    || connections.account.policy.balance.is_some()
            );
            assert_eq!(
                value["managedModelDiscovery"].as_bool().unwrap_or_default(),
                connections.account.policy.managed_model_discovery
            );
            RecoveryPlugin::Codex(assets, Box::new(policy))
        }
        TargetApp::Claude => {
            let config = super::claude_portal_config(connections, addon)
                .map_err(|_| "Claude policy unavailable")?;
            assert!(
                config.balance_helper == pin && config.brand_name == portal.display_name.trim()
            );
            assert!(config.allow_custom_endpoints == connections.flavor.allow_custom_endpoints);
            assert!(config.allow_mode_relaunch);
            assert!(config.model_endpoint == super::managed_model_endpoint(connections).0);
            assert!(config.badge_icon_data_url.as_deref() == badge);
            assert_eq!(config.actions.len(), action_count(PortalClient::Claude));
            RecoveryPlugin::Claude(Box::new(config))
        }
        TargetApp::Antigravity => {
            let config = super::antigravity_portal_config(state, connections, addon)
                .map_err(|_| "Antigravity policy unavailable")?;
            assert!(
                pin.is_some()
                    && config.balance_helper == pin
                    && config.brand_name == portal.display_name.trim()
            );
            assert!(config.allow_custom_endpoints == connections.flavor.allow_custom_endpoints);
            assert!(config.allow_route_switch);
            assert!(config.model_endpoint == super::managed_model_endpoint(connections).0);
            assert_eq!(
                config.balance_endpoint_url.is_some(),
                connections.account.policy.balance.is_some()
            );
            assert!(Path::new(&config.route_state_path)
                .starts_with(state.coordinator.shared_state.base_dir()));
            assert!(config.badge_icon_data_url.as_deref() == badge);
            assert_eq!(
                config.actions.len(),
                action_count(PortalClient::Antigravity)
            );
            RecoveryPlugin::Antigravity(Box::new(config))
        }
    };
    Ok(expected)
}

#[test]
fn mode_and_input_must_agree_with_the_build() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    assert!(request(None, None, None, false).unwrap().is_none());
    assert!(request(Some("default"), Some(root), None, false)
        .unwrap()
        .is_some());
    assert!(request(Some("configured"), Some(root), None, true)
        .unwrap()
        .is_some());
    for (track, external) in [
        ("default", true),
        ("configured", false),
        ("fixture", true),
        ("", false),
    ] {
        assert!(request(Some(track), Some(root), None, external).is_err());
    }
    assert!(request(None, None, Some("claude"), true).is_err());
    assert!(request(None, Some(root), None, true).is_err());
    assert!(request(Some("default"), None, None, false).is_err());
}

#[test]
fn both_public_and_private_policy_drift_are_rejected() {
    let connections = ConnectionIpcState::production();
    let mut compiled = flavor_config::CompiledFlavor {
        public: connections.flavor.clone(),
        account: connections.account.policy.clone(),
    };
    verify_embedded(&compiled, &connections).unwrap();
    compiled.public.branding.theme_accent = Some("drift".into());
    assert!(verify_embedded(&compiled, &connections).is_err());
    compiled.public = connections.flavor.clone();
    compiled.account.managed_model_discovery = !compiled.account.managed_model_discovery;
    assert!(verify_embedded(&compiled, &connections).is_err());
}
