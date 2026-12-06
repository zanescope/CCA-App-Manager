use super::*;
use tauri::Manager;
use workbench::PrivacyMode;

#[test]
fn privacy_survives_restart_and_legacy_sidebar_sync_cannot_replace_the_saved_choice() {
    let fixture = Fixture::new();
    let file = fixture.root.join("state/privacy-mode.json");
    for custom_endpoints in [false, true] {
        let (app, view) = fixture.open_with_policy(&[], custom_endpoints);
        let privacy = app.state::<PrivacyMode>();
        assert!(privacy.sidebar_hidden());
        invoke(
            &view,
            "set_portal_sidebar_privacy",
            json!({"privacyMode":false}),
        )
        .unwrap();
        assert!(privacy.sidebar_hidden());
        assert_eq!(invoke(&view, "get_privacy_mode", json!({})).unwrap(), true);
        if !custom_endpoints {
            assert!(!file.exists());
        }
        invoke(&view, "set_privacy_mode", json!({"privacyMode": false})).unwrap();
        assert!(!privacy.sidebar_hidden());
        privacy.reset_sidebar();
        assert!(privacy.sidebar_hidden());
        assert_eq!(invoke(&view, "get_privacy_mode", json!({})).unwrap(), false);
        assert!(!privacy.sidebar_hidden());
        drop(view);
        drop(app);

        let (restarted, view) = fixture.open_with_policy(&[], custom_endpoints);
        let privacy = restarted.state::<PrivacyMode>();
        assert!(privacy.sidebar_hidden());
        assert_eq!(invoke(&view, "get_privacy_mode", json!({})).unwrap(), false);
        assert!(!privacy.sidebar_hidden());
        invoke(&view, "set_privacy_mode", json!({"privacyMode": true})).unwrap();
        assert!(privacy.sidebar_hidden());
    }
    assert_eq!(fs::read(file).unwrap(), b"true");
}

#[test]
fn privacy_fails_closed_on_external_change_corrupt_data_or_failed_save_and_can_be_repaired() {
    let fixture = Fixture::new();
    let (app, view) = fixture.open(&[]);
    let privacy = app.state::<PrivacyMode>();
    let dir = fixture.root.join("state");
    let file = dir.join("privacy-mode.json");
    invoke(&view, "set_privacy_mode", json!({"privacyMode": false})).unwrap();
    assert!(!privacy.sidebar_hidden());
    PrivacyMode::new(&dir).set(true).unwrap();
    assert!(privacy.sidebar_hidden());

    for invalid in [KEY.as_bytes(), b"false trailing", &[b' '; 128]] {
        invoke(&view, "set_privacy_mode", json!({"privacyMode": false})).unwrap();
        fs::write(&file, invalid).unwrap();
        assert!(privacy.sidebar_hidden());
        let err = invoke(&view, "get_privacy_mode", json!({})).unwrap_err();
        assert_eq!(err["code"], "integrity_mismatch");
        assert_eq!(fs::read(&file).unwrap(), invalid);
    }
    // Failed enable over a previously saved opt-out must survive a renderer reload
    // in the running process. An explicit successful save repairs the preference.
    invoke(&view, "set_privacy_mode", json!({"privacyMode": false})).unwrap();
    let previous = dir.join("previous");
    fs::rename(&file, &previous).unwrap();
    fs::create_dir(&file).unwrap();
    assert!(invoke(&view, "set_privacy_mode", json!({"privacyMode": true})).is_err());
    assert!(privacy.sidebar_hidden());
    fs::remove_dir(&file).unwrap();
    fs::rename(previous, &file).unwrap();
    // The independent portal may start after the original writer has gone.
    // Restoring an old opt-out cannot clear the interrupted save marker.
    let separate_window = PrivacyMode::new(&dir);
    assert!(separate_window.read().unwrap());
    assert!(separate_window.sidebar_hidden());
    privacy.reset_sidebar();
    assert!(invoke(&view, "get_privacy_mode", json!({})).is_err());
    assert!(privacy.sidebar_hidden());
    invoke(&view, "set_privacy_mode", json!({"privacyMode": true})).unwrap();
    assert_eq!(invoke(&view, "get_privacy_mode", json!({})).unwrap(), true);
}
