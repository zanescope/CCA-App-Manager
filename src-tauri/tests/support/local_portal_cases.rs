use super::*;
use cca_app_manager_lib::{flavor::PortalAction, local_portal::LocalPortal};

fn portal_link(action: &str) -> String {
    format!(
        "{}-portal://portal?flavor=test-distribution&portal=account&app=codex&action={action}",
        external_scheme()
    )
}

fn configured() -> BuildFlavor {
    let mut f = super::portal_cases::locked_fixture();
    let portal = f.client_portal.as_mut().unwrap();
    portal.status_enabled = true;
    portal.actions.push(PortalAction::ManagerDeepLink {
        id: "switch_saved_provider".into(),
        label: "Saved".into(),
    });
    f
}

#[test]
fn antigravity_app_status_is_bound_to_the_single_desktop_client() {
    use super::connection_import_cases::{import_preview, receive};
    let f = Fixture::new();
    let mut flavor = configured();
    flavor.client_portal.as_mut().unwrap().clients.codex = false;
    let link = portal_link("account_status").replace("app=codex", "app=antigravity");
    let manager = "cca://portal?flavor=test-distribution&portal=account&app=antigravity&action=account_status";
    let target = LocalPortal::from_uri(&link, &flavor).unwrap();
    assert!(LocalPortal::from_uri(&link.replace('?', "/?"), &flavor).is_some());
    for wrong in [
        link.replace("test-distribution", "other"),
        link.replace("portal=account", "portal=other"),
        link.replace("app=antigravity", "app=codex"),
        link.replace("app=antigravity", "app=%61ntigravity"),
        link.replace("account_status", "switch_official"),
        link.replace("account_status", "switch_saved_provider"),
        format!("{link}&confirm=true"),
        format!("{link}#fragment"),
    ] {
        assert!(LocalPortal::from_uri(&wrong, &flavor).is_none());
    }
    let (_app, view) = f.surface(flavor.clone(), None, Some(target));
    let ctx = invoke(&view, "local_portal_context", json!({})).unwrap();
    assert_eq!(ctx["client"], "antigravity");
    assert_eq!(ctx["action"], "account_status");
    assert_eq!(ctx["links"], json!([{"id":"balance","label":"Account"}]));
    let status = invoke(&view, "local_portal_status", json!({"refresh":false})).unwrap();
    assert!(status["balanceCny"].is_null() && status["lowBalance"] == false);
    for (cmd, args) in [
        ("local_portal_preview", json!({})),
        ("local_portal_confirm", json!({"confirmation":"invalid"})),
        ("local_portal_discard", json!({"confirmation":"invalid"})),
        ("local_portal_open", json!({"actionId":"switch_official"})),
    ] {
        assert!(invoke(&view, cmd, args).is_err(), "{cmd}");
    }
    let (app, view) = f.with_flavor(flavor);
    let draft = receive(&app, &view, manager);
    assert_eq!(draft["kind"], "portalStatus");
    assert_eq!(draft["client"], "antigravity");
    assert!(import_preview(&view, &draft, None).is_err());
    for action in ["switch_official", "switch_saved_provider"] {
        assert_eq!(
            receive(&app, &view, &manager.replace("account_status", action))["kind"],
            "rejected"
        );
    }
    assert!(f.memory.values.lock().unwrap().is_empty());
    assert!(f.opened.lock().unwrap().is_empty());
}

#[test]
fn antigravity_ide_and_public_only_distributions_reject_the_local_account_uri() {
    let mut flavor = configured();
    let portal = flavor.client_portal.as_mut().unwrap();
    portal.clients.codex = false;
    portal.presentations.antigravity =
        Some(cca_app_manager_lib::flavor::PortalPresentation::IdeStatusBar);
    let link = portal_link("account_status").replace("app=codex", "app=antigravity");
    assert!(LocalPortal::from_uri(&link, &flavor).is_none());
    let portal = flavor.client_portal.as_mut().unwrap();
    portal.presentations.antigravity = None;
    portal.status_enabled = false;
    assert!(LocalPortal::from_uri(&link, &flavor).is_none());
    flavor
        .client_portal
        .as_mut()
        .unwrap()
        .antigravity_app_mcp_url = Some("https://account.example.org/mcp".into());
    assert!(LocalPortal::from_uri(&link, &flavor).is_none());
}

#[test]
fn local_portal_binds_a_single_build_issued_target_and_narrow_surface() {
    let f = Fixture::new();
    let flavor = configured();
    let link = portal_link("account_status");
    for wrong in [
        link.replacen("-portal:", ":", 1),
        link.replace("test-distribution", "other"),
        link.replace("portal=account", "portal=other"),
        link.replace("app=codex", "app=claude"),
        link.replace("app=codex", "app=antigravity"),
        format!("{link}&confirm=true"),
        format!("{link}#fragment"),
        link.replace("://portal?", "://portal/private?"),
    ] {
        assert!(LocalPortal::from_uri(&wrong, &flavor).is_none());
    }
    let target = LocalPortal::from_uri(&link.replace('?', "/?"), &flavor).unwrap();
    let (app, view) = f.surface(flavor, None, Some(target));
    let ctx = invoke(&view, "local_portal_context", json!({})).unwrap();
    assert_eq!(
        (&ctx["client"], &ctx["action"]),
        (&json!("codex"), &json!("account_status"))
    );
    assert_eq!(ctx["links"], json!([{"id":"balance","label":"Account"}]));
    let other = tauri::WebviewWindowBuilder::new(
        &app,
        "main",
        tauri::WebviewUrl::App("portal-runtime.html".into()),
    )
    .build()
    .unwrap();
    assert!(invoke(&other, "local_portal_context", json!({})).is_err());
    for (cmd, args) in [
        ("get_build_flavor", json!({})),
        ("get_audit_logs", json!({"privacyMode":true})),
        ("local_portal_preview", json!({})),
        ("local_portal_confirm", json!({"confirmation":"invalid"})),
        ("local_portal_context", json!({"client":"other"})),
        (
            "local_portal_status",
            json!({"refresh":false,"url":"https://other.invalid"}),
        ),
        ("local_portal_open", json!({"actionId":"homepage"})),
        ("local_portal_open", json!({"actionId":"switch_official"})),
    ] {
        assert!(invoke(&view, cmd, args).is_err(), "{cmd}");
    }
    assert!(f.opened.lock().unwrap().is_empty());
    invoke(&view, "local_portal_open", json!({"actionId":"balance"})).unwrap();
    assert_eq!(
        f.opened.lock().unwrap().as_slice(),
        ["https://account.example.org/account"]
    );
    assert_eq!(
        invoke(&view, "local_portal_privacy", json!({})).unwrap(),
        true
    );
    let status = invoke(&view, "local_portal_status", json!({"refresh":false})).unwrap();
    assert!(status["balanceCny"].is_null() && status["lowBalance"] == false);
}

#[test]
fn local_portal_switches_only_after_its_current_receipt_is_confirmed() {
    let f = Fixture::new();
    let flavor = configured();
    let (_manager_app, manager) = f.with_flavor(flavor.clone());
    let provider = preview(&manager, selection("gateway.fixture.test"));
    assert_eq!(confirm(&manager, &provider).unwrap(), "Provider");
    let files = || {
        [
            fs::read(f.home.join("auth.json")).unwrap(),
            fs::read(f.home.join("config.toml")).unwrap(),
        ]
    };
    let initial = files();
    let open = |action: &str| {
        f.surface(
            flavor.clone(),
            None,
            Some(LocalPortal::from_uri(&portal_link(action), &flavor).unwrap()),
        )
    };
    let (_official_app, official) = open("switch_official");
    let (_saved_app, saved) = open("switch_saved_provider");
    assert!(invoke(&saved, "local_portal_preview", json!({})).is_err());
    assert!(invoke(
        &official,
        "local_portal_open",
        json!({"actionId":"balance"})
    )
    .is_err());
    assert!(invoke(&official, "local_portal_status", json!({"refresh":false})).is_err());
    let plan = || invoke(&official, "local_portal_preview", json!({})).unwrap();
    let first = plan();
    let token = |p: &Value| json!({"confirmation":p["confirmation"]});
    let current = plan();
    assert!(invoke(&official, "local_portal_confirm", token(&first)).is_err());
    assert!(invoke(&saved, "local_portal_confirm", token(&current)).is_err());
    assert_eq!(
        invoke(&official, "local_portal_discard", token(&current)).unwrap(),
        true
    );
    assert!(invoke(&official, "local_portal_confirm", token(&current)).is_err());
    assert_eq!(files(), initial);
    let accepted = plan();
    assert_eq!(
        invoke(&official, "local_portal_confirm", token(&accepted)).unwrap(),
        "Official"
    );
    assert!(invoke(&official, "local_portal_confirm", token(&accepted)).is_err());
    assert_eq!(files(), [f.auth.clone(), CONFIG.as_bytes().to_vec()]);
    let restore = invoke(&saved, "local_portal_preview", json!({})).unwrap();
    assert_eq!(restore["from"], "Official");
    assert_eq!(
        invoke(&saved, "local_portal_confirm", token(&restore)).unwrap(),
        "Provider"
    );
    assert_eq!(files(), initial);
}

#[test]
fn local_portal_saved_preview_is_blocked_while_manager_recovers_an_interrupted_switch() {
    let f = Fixture::new();
    let flavor = configured();
    let (_app, manager) = f.with_flavor(flavor.clone());
    let provider = preview(&manager, selection("gateway.fixture.test"));
    confirm(&manager, &provider).unwrap();
    let official = preview(&manager, json!({"kind":"official"}));
    confirm(&manager, &official).unwrap();
    let uri = portal_link("switch_saved_provider");
    let target = LocalPortal::from_uri(&uri, &flavor).unwrap();
    let (_local_app, local) = f.surface(flavor, None, Some(target));
    let stale = invoke(&local, "local_portal_preview", json!({})).unwrap();
    let conflicting = preview(&manager, json!({"kind":"savedProvider"}));
    f.memory.fail_intent.store(true, Ordering::SeqCst);
    assert!(confirm(&manager, &conflicting).is_err());
    assert_eq!(status(&manager)["recoveryPending"], true);
    let token = json!({"confirmation":stale["confirmation"]});
    assert!(invoke(&local, "local_portal_confirm", token.clone()).is_err());
    assert!(invoke(&local, "local_portal_preview", json!({})).is_err());
    assert!(invoke(
        &local,
        "recover_connection_switch",
        json!({"client":"codex"})
    )
    .is_err());
    assert_eq!(status(&manager)["recoveryPending"], true);
    assert_eq!(
        fs::read(f.home.join("config.toml")).unwrap(),
        CONFIG.as_bytes()
    );
    assert_eq!(fs::read(f.home.join("auth.json")).unwrap(), f.auth);
    assert_eq!(
        invoke(
            &manager,
            "recover_connection_switch",
            json!({"client":"codex"})
        )
        .unwrap(),
        "Provider"
    );
    assert!(invoke(&local, "local_portal_confirm", token).is_err());
    assert!(invoke(&local, "local_portal_preview", json!({})).is_err());
}
