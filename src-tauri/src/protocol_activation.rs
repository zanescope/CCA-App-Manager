//! The bundler registers the scheme. The running app handles URLs in native code
//! because the deep-link runtime plugin would publish the original URL to JavaScript.
use crate::connections::ConnectionIpcState;
use tauri::{AppHandle, Emitter, Manager, Runtime};

const EVENT: &str = "cca://connection-import";

/// Store the cold launch before admitting forwarded activations. The renderer
/// subscribes to the wakeup and then reads the native inbox on its first mount.
pub fn with_desktop_protocol<R: Runtime>(
    builder: tauri::Builder<R>,
    _connections: &ConnectionIpcState,
) -> tauri::Builder<R> {
    #[cfg(any(windows, target_os = "linux"))]
    {
        receive_arguments(_connections, std::env::args_os().skip(1));
        builder.plugin(single_instance())
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        builder
    }
}

pub(crate) fn wake_main<R: Runtime>(app: &AppHandle<R>) {
    let _ = app.emit_to("main", EVENT, ());
    focus_main(app);
}

fn focus_main<R: Runtime>(app: &AppHandle<R>) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

#[cfg(any(test, target_os = "macos"))]
pub(super) fn opened<R: Runtime>(app: &AppHandle<R>, urls: &[tauri::Url]) {
    if let [url] = urls {
        if app
            .state::<ConnectionIpcState>()
            .receive_connection_link(url.as_str())
        {
            wake_main(app);
        }
    }
}

#[cfg(any(windows, target_os = "linux"))]
fn receive_arguments<S: AsRef<std::ffi::OsStr>>(
    state: &ConnectionIpcState,
    mut args: impl Iterator<Item = S>,
) -> bool {
    let (Some(argument), None) = (args.next(), args.next()) else {
        return false;
    };
    argument
        .as_ref()
        .to_str()
        .is_some_and(|raw| state.receive_connection_link(raw))
}

#[cfg(any(windows, target_os = "linux"))]
fn single_instance<R: Runtime>() -> tauri::plugin::TauriPlugin<R> {
    tauri_plugin_single_instance::init(|app, args, _cwd| {
        let args = zeroize::Zeroizing::new(args);
        if args.len() == 1 {
            focus_main(app);
        } else if receive_arguments(&app.state::<ConnectionIpcState>(), args.iter().skip(1)) {
            wake_main(app);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use tauri::test::{mock_builder, mock_context, noop_assets};
    use tauri::{Listener, WebviewWindowBuilder};

    const OFFICIAL: &str = "cca://switch-mode?app=codex&mode=official";

    #[test]
    fn linux_bundles_forward_one_url_and_use_the_edition_mime_types() {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        for format in ["deb", "rpm"] {
            assert_eq!(
                config["bundle"]["linux"][format]["desktopTemplate"],
                "linux/cca-app-manager.desktop"
            );
        }
        let desktop_entry = include_str!("../linux/cca-app-manager.desktop");
        assert_eq!(
            desktop_entry.lines().find(|line| line.starts_with("Exec=")),
            Some("Exec={{exec}} %u")
        );
        assert!(desktop_entry
            .lines()
            .any(|line| line == "MimeType={{mime_type}};"));
    }

    #[test]
    fn packaged_scheme_and_opened_event_deliver_one_native_request_and_a_payload_free_main_wakeup()
    {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        assert_eq!(
            config["plugins"]["deep-link"]["desktop"]["schemes"],
            serde_json::json!(["cca"])
        );
        let portal: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.portal.conf.json")).unwrap();
        assert_eq!(
            portal["plugins"]["deep-link"]["desktop"]["schemes"],
            serde_json::json!(["cca", "cca-portal"])
        );
        let app = mock_builder()
            .manage(ConnectionIpcState::production())
            .build(mock_context(noop_assets()))
            .unwrap();
        let main = WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();
        let other = WebviewWindowBuilder::new(&app, "other", Default::default())
            .build()
            .unwrap();
        let (send, recv) = mpsc::channel();
        let wrong = send.clone();
        other.listen(EVENT, move |_| {
            wrong.send(String::from("wrong-window")).unwrap();
        });
        main.listen(EVENT, move |event| {
            send.send(event.payload().to_owned()).unwrap();
        });
        let url: tauri::Url = OFFICIAL.parse().unwrap();
        opened(app.handle(), &[]);
        opened(app.handle(), &[url.clone(), url.clone()]);
        assert!(recv.try_recv().is_err());
        opened(app.handle(), &[url]);
        assert_eq!(recv.try_recv().unwrap(), "null");
        assert!(recv.try_recv().is_err());
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn cold_and_forwarded_arguments_require_exactly_one_url() {
        let inbox = ConnectionIpcState::production();
        for args in [
            vec![],
            vec![OFFICIAL, "--confirm"],
            vec!["--confirm", OFFICIAL],
            vec![OFFICIAL, OFFICIAL],
        ] {
            assert!(!receive_arguments(&inbox, args.into_iter()));
        }
        assert!(receive_arguments(&inbox, [OFFICIAL].into_iter()));
    }
}
