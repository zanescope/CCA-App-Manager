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
        #[cfg(target_os = "linux")]
        let builder = builder.plugin(forward_activation());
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

// Launch Services can split a single open([url1, url2]) into consecutive
// one-URL callbacks with no batch identifier. Only admit an isolated event.
// The main queue serializes arrivals with delivery. Replacing the ticket
// invalidates even a timer which became ready while the main queue was busy.
#[cfg(target_os = "macos")]
#[derive(Default)]
pub(super) struct MacOpenBatch {
    last: Option<std::time::Instant>,
    ticket: Option<std::sync::Arc<()>>,
}

#[cfg(target_os = "macos")]
impl MacOpenBatch {
    pub(super) const QUIET: std::time::Duration = std::time::Duration::from_millis(120);

    fn admit(&mut self, count: usize, now: std::time::Instant) -> Option<std::sync::Weak<()>> {
        self.ticket = None;
        let grouped = self
            .last
            .replace(now)
            .is_some_and(|previous| now.duration_since(previous) < Self::QUIET);
        if count != 1 || grouped {
            return None;
        }
        let ticket = self.ticket.insert(std::sync::Arc::new(()));
        Some(std::sync::Arc::downgrade(ticket))
    }

    pub(super) fn receive<R: Runtime>(&mut self, app: &AppHandle<R>, urls: Vec<tauri::Url>) {
        let Some(ticket) = self.admit(urls.len(), std::time::Instant::now()) else {
            return;
        };
        let app = app.clone();
        let when = dispatch2::DispatchTime::try_from(Self::QUIET).expect("bounded delay");
        let _ = dispatch2::DispatchQueue::main().after(when, move || {
            if ticket.upgrade().is_some() {
                opened(&app, &urls);
            }
        });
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
    args: impl Iterator<Item = S>,
) -> bool {
    #[cfg(target_os = "linux")]
    let mut args = args.filter(|arg| !arg.as_ref().to_str().is_some_and(desktop_flag));
    #[cfg(not(target_os = "linux"))]
    let mut args = args;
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
        #[cfg(target_os = "linux")]
        let (args, token) = {
            let mut args = args;
            let token = args
                .last()
                .and_then(|s| s.strip_prefix("--xdg-activation-token="))
                .filter(|v| valid_token(v))
                .map(str::to_owned);
            if token.is_some() {
                args.pop();
            }
            args.retain(|value| !desktop_flag(value));
            (args, token)
        };
        let args = zeroize::Zeroizing::new(args);
        if args.len() != 1
            && !receive_arguments(&app.state::<ConnectionIpcState>(), args.iter().skip(1))
        {
            return;
        }
        if args.len() == 1 {
            focus_main(app);
        } else {
            wake_main(app);
        }
        #[cfg(target_os = "linux")]
        if let Some(token) = token {
            activate(app, token);
        }
    })
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn desktop_flag(value: &str) -> bool {
    if value.len() > 1024 || value.contains("://") || value.contains(char::is_control) {
        return false;
    }
    matches!(
        value,
        "--no-sandbox"
            | "--disable-gpu"
            | "--disable-dev-shm-usage"
            | "--enable-wayland-ime"
            | "--no-startup-window"
            | "--"
    ) || [
        "--ozone-platform=",
        "--ozone-platform-hint=",
        "--enable-features=",
        "--disable-features=",
        "--gtk-version=",
        "--class=",
    ]
    .iter()
    .any(|s| value.starts_with(s))
}

#[cfg(any(target_os = "linux", test))]
fn activation_bus(identifier: &str) -> (String, String) {
    let name = format!("{identifier}.SingleInstance");
    let path = format!("/{}", name.replace('.', "/").replace('-', "_"));
    (name, path)
}

#[cfg(any(target_os = "linux", test))]
fn valid_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= 1024
        && !token.contains("://")
        && !token.chars().any(|c| c.is_control() || c.is_whitespace())
}

#[cfg(target_os = "linux")]
fn forward_activation<R: Runtime>() -> tauri::plugin::TauriPlugin<R> {
    // The ordinary single-instance transport only forwards argv and cwd.
    // Forward the compositor token to an existing owner in the same call as
    // its single URL. Never put it in argv of a child or a webview event.
    tauri::plugin::Builder::new("xdg-activation")
        .setup(|app, _| {
            let Ok(token) = std::env::var("XDG_ACTIVATION_TOKEN") else {
                return Ok(());
            };
            if !valid_token(&token) {
                return Ok(());
            }
            let mut args = zeroize::Zeroizing::new(
                std::env::args_os()
                    .map(|s| s.to_string_lossy().into_owned())
                    .collect::<Vec<_>>(),
            );
            if args.iter().skip(1).filter(|a| !desktop_flag(a)).count() > 1 {
                return Ok(());
            }
            let (name, path) = activation_bus(&app.config().identifier);
            let Ok(connection) = zbus::blocking::Connection::session() else {
                return Ok(());
            };
            args.push(format!("--xdg-activation-token={token}"));
            let body = (args.as_slice(), "");
            if connection
                .call_method(
                    Some(name.as_str()),
                    path.as_str(),
                    Some("org.SingleInstance.DBus"),
                    "ExecuteCallback",
                    &body,
                )
                .is_ok()
            {
                app.cleanup_before_exit();
                std::process::exit(0)
            }
            Ok(())
        })
        .build()
}

#[cfg(target_os = "linux")]
fn activate<R: Runtime>(app: &AppHandle<R>, token: String) {
    let app = app.clone();
    let ui = app.clone();
    let _ = app.run_on_main_thread(move || {
        use gtk::prelude::GtkWindowExt;
        if let Some(view) = ui.get_webview_window("main") {
            if let Ok(window) = view.gtk_window() {
                window.set_startup_id(&token);
            }
        }
        focus_main(&ui);
    });
}

#[test]
fn linux_activation_matches_the_single_instance_bus_path_without_swallowing_protocol_links() {
    let (name, path) = activation_bus("org.cca-app-manager.desktop");
    assert_eq!(name, "org.cca-app-manager.desktop.SingleInstance");
    assert_eq!(path, "/org/cca_app_manager/desktop/SingleInstance");
    assert!(valid_token("wayland-123_TIME45"));
    assert!(!valid_token("cca://portal?app=codex"));
    assert!(!valid_token("invalid\n"));
}

#[test]
fn linux_flags_do_not_hide_a_second_uri_or_authorize_an_action() {
    for flag in [
        "--ozone-platform=wayland",
        "--no-sandbox",
        "--enable-features=UseOzonePlatform",
        "--gtk-version=3",
    ] {
        assert!(desktop_flag(flag));
    }
    for raw in [
        "--confirm",
        "--enable-features=cca://switch-mode",
        "cca://import",
        "--class=x\n",
    ] {
        assert!(!desktop_flag(raw));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use tauri::test::{mock_builder, mock_context, noop_assets};
    use tauri::{Listener, WebviewWindowBuilder};

    #[cfg(target_os = "macos")]
    #[test]
    fn split_mac_events_reject_the_entire_burst_then_allow_a_fresh_click() {
        let mut batch = MacOpenBatch::default();
        let start = std::time::Instant::now();
        let step = MacOpenBatch::QUIET / 2;
        let first = batch.admit(1, start).unwrap();
        assert!(batch.admit(1, start + step).is_none());
        assert!(first.upgrade().is_none());
        // Measure from the most recent arrival, including rejected arrivals.
        assert!(batch.admit(1, start + step * 2).is_none());
        let retry = batch.admit(1, start + step * 4).unwrap();
        assert!(retry.upgrade().is_some());
        drop(batch);
        assert!(retry.upgrade().is_none());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_multiple_urls_and_delayed_callbacks_never_publish_a_stale_request() {
        let start = std::time::Instant::now();
        let mut batch = MacOpenBatch::default();
        let gap = MacOpenBatch::QUIET;
        let first = batch.admit(1, start).unwrap();
        assert!(batch.admit(2, start + gap).is_none());
        assert!(first.upgrade().is_none());
        assert!(batch.admit(0, start + gap * 2).is_none());
        let old = batch.admit(1, start + gap * 3).unwrap();
        let next = batch.admit(1, start + gap * 5).unwrap();
        assert!(old.upgrade().is_none());
        assert!(next.upgrade().is_some());
    }

    fn official_link() -> String {
        let scheme = crate::desktop_scheme::external_scheme();
        format!("{scheme}://switch-mode?app=codex&mode=official")
    }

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
        let scheme = crate::desktop_scheme::external_scheme();
        let schemes = &config["plugins"]["deep-link"]["desktop"]["schemes"];
        assert!(
            schemes == &serde_json::json!([scheme])
                || (!cfg!(target_os = "macos")
                    && schemes == &serde_json::json!([scheme, format!("{scheme}-portal")]))
        );
        assert_eq!(EVENT, "cca://connection-import");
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
        let url: tauri::Url = official_link().parse().unwrap();
        let foreign = if scheme == "cca" {
            "other-edition"
        } else {
            "cca"
        };
        let mut wrong_edition = url.clone();
        wrong_edition.set_scheme(foreign).unwrap();
        opened(app.handle(), &[wrong_edition]);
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
        let link = official_link();
        let official = link.as_str();
        for args in [
            vec![],
            vec![official, "--confirm"],
            vec!["--confirm", official],
            vec![official, official],
        ] {
            assert!(!receive_arguments(&inbox, args.into_iter()));
        }
        assert!(receive_arguments(&inbox, [official].into_iter()));
    }
}
