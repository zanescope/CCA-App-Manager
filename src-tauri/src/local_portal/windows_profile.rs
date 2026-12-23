//! Retire the local status page's private WebView2 user data folder after native release.
use std::cell::RefCell;
use std::io::ErrorKind;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tauri::{AppHandle, ExitRequestApi, Manager, Runtime, WebviewWindow};
use tokio::sync::oneshot;
use webview2_com::{
    BrowserProcessExitedEventHandler, Microsoft::Web::WebView2::Win32::ICoreWebView2Environment5,
};
use windows_core::Interface;

// The window and single-instance lock are already gone during normal teardown.
// A busy runtime can keep its GPU process alive for tens of seconds after close.
// This ceiling is only for a lost notification. Never infer release from elapsed time.
const RELEASE_TIMEOUT: Duration = Duration::from_secs(45);
const REMOVE_TIMEOUT: Duration = Duration::from_secs(3);

thread_local! {
    // The status page owns a single WebView2 environment. Its COM subscription stays on the UI thread.
    static SUBSCRIPTION: RefCell<Option<Subscription>> = const { RefCell::new(None) };
}

struct Subscription {
    environment: ICoreWebView2Environment5,
    token: i64,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        // SAFETY: The environment and token came from this UI thread and remain valid here.
        let _ = unsafe { self.environment.remove_BrowserProcessExited(self.token) };
    }
}

pub(super) fn detach() {
    SUBSCRIPTION.with(|subscription| drop(subscription.take()));
}

#[derive(Default, Debug)]
enum State {
    #[default]
    Unavailable,
    Watching,
    Waiting(oneshot::Sender<()>),
    Released,
    TimedOut,
}

enum ExitDecision {
    Proceed,
    KeepWaiting,
    StartWaiting(oneshot::Receiver<()>),
}

impl State {
    fn request_exit(&mut self) -> ExitDecision {
        match self {
            Self::Watching => {
                let (tx, rx) = oneshot::channel();
                *self = Self::Waiting(tx);
                ExitDecision::StartWaiting(rx)
            }
            Self::Waiting(_) => ExitDecision::KeepWaiting,
            _ => ExitDecision::Proceed,
        }
    }

    fn released(&mut self) {
        if let Self::Waiting(tx) = std::mem::replace(self, Self::Released) {
            let _ = tx.send(());
        }
    }
}

#[derive(Clone, Default)]
pub(super) struct BrowserRelease(Arc<Mutex<State>>);

impl BrowserRelease {
    pub(super) fn watch<R: Runtime>(&self, window: &WebviewWindow<R>) {
        let state = Arc::clone(&self.0);
        let registered = window.with_webview(move |view| {
            let Ok(environment) = view.environment().cast::<ICoreWebView2Environment5>() else {
                eprintln!("The local status page could not watch WebView2 profile release.");
                return;
            };
            let callback_state = Arc::clone(&state);
            let callback = BrowserProcessExitedEventHandler::create(Box::new(move |_, _| {
                // Do not re-enter the event loop or close the environment from its COM callback.
                callback_state.lock().unwrap().released();
                Ok(())
            }));
            let mut token = 0;
            *state.lock().unwrap() = State::Watching;
            // SAFETY: The WebView2 environment belongs to this UI callback and token is writable.
            if unsafe { environment.add_BrowserProcessExited(&callback, &mut token) }.is_err() {
                *state.lock().unwrap() = State::Unavailable;
                eprintln!("The local status page could not watch WebView2 profile release.");
                return;
            }
            drop(SUBSCRIPTION.with(|slot| slot.replace(Some(Subscription { environment, token }))));
        });
        if registered.is_err() {
            eprintln!("The local status page could not watch WebView2 profile release.");
        }
    }

    pub(super) fn delay_exit<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        api: &ExitRequestApi,
        code: Option<i32>,
    ) {
        let decision = self.0.lock().unwrap().request_exit();
        let released = match decision {
            ExitDecision::Proceed => return,
            ExitDecision::KeepWaiting => return api.prevent_exit(),
            ExitDecision::StartWaiting(rx) => rx,
        };
        api.prevent_exit();
        // An explicit exit can arrive before the window has closed its controller.
        if code.is_some() {
            if let Some(window) = app.get_webview_window(super::LABEL) {
                let _ = window.close();
            }
        }
        let app = app.clone();
        let release = self.clone();
        tauri::async_runtime::spawn(async move {
            release.wait_for_browser(released, RELEASE_TIMEOUT).await;
            app.exit(code.unwrap_or(0));
        });
    }

    async fn wait_for_browser(&self, released: oneshot::Receiver<()>, limit: Duration) {
        if !matches!(tokio::time::timeout(limit, released).await, Ok(Ok(()))) {
            let mut state = self.0.lock().unwrap();
            // A release racing the deadline still authorizes cleanup.
            if matches!(*state, State::Waiting(_)) {
                *state = State::TimedOut;
            }
        }
    }

    pub(super) fn clean(&self, directory: &mut tempfile::TempDir) {
        // This function owns deletion, including the decision to leave an in-use profile alone.
        directory.disable_cleanup(true);
        if !matches!(*self.0.lock().unwrap(), State::Released) {
            eprintln!("The local status page exited before WebView2 confirmed profile release.");
            return;
        }
        // Antivirus or an older runtime can still leave a transient Windows file lock.
        let until = Instant::now() + REMOVE_TIMEOUT;
        while let Err(error) = std::fs::remove_dir_all(directory.path()) {
            if error.kind() == ErrorKind::NotFound {
                return;
            }
            if !matches!(error.raw_os_error(), Some(5 | 32 | 33 | 145)) || Instant::now() >= until {
                eprintln!("The local status page could not remove its temporary WebView2 profile.");
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn watching() -> (BrowserRelease, oneshot::Receiver<()>) {
        let release = BrowserRelease(Arc::new(Mutex::new(State::Watching)));
        let ExitDecision::StartWaiting(rx) = release.0.lock().unwrap().request_exit() else {
            panic!("first exit must wait");
        };
        (release, rx)
    }

    #[tokio::test]
    async fn one_browser_event_unblocks_only_the_first_exit_and_retires_its_profile() {
        let mut profile = tempfile::tempdir().unwrap();
        let (release, rx) = watching();
        assert!(matches!(
            release.0.lock().unwrap().request_exit(),
            ExitDecision::KeepWaiting
        ));
        release.0.lock().unwrap().released();
        release.wait_for_browser(rx, RELEASE_TIMEOUT).await;
        assert!(matches!(
            release.0.lock().unwrap().request_exit(),
            ExitDecision::Proceed
        ));
        release.clean(&mut profile);
        assert!(!profile.path().exists());
    }

    #[test]
    fn release_before_exit_needs_no_timer() {
        let mut state = State::Watching;
        state.released();
        assert!(matches!(state.request_exit(), ExitDecision::Proceed));
    }

    #[tokio::test]
    async fn timeout_or_failed_subscription_never_deletes_an_unconfirmed_profile() {
        let (release, rx) = watching();
        release.wait_for_browser(rx, Duration::ZERO).await;
        assert!(matches!(*release.0.lock().unwrap(), State::TimedOut));
        for unavailable in [release, BrowserRelease::default()] {
            let mut profile = tempfile::tempdir().unwrap();
            unavailable.clean(&mut profile);
            assert!(profile.path().is_dir());
            profile.close().unwrap();
        }
    }

    #[tokio::test]
    async fn late_notification_before_cleanup_can_still_release_the_directory() {
        let (release, rx) = watching();
        release.wait_for_browser(rx, Duration::ZERO).await;
        release.0.lock().unwrap().released();
        let mut profile = tempfile::tempdir().unwrap();
        release.clean(&mut profile);
        assert!(!profile.path().exists());
    }
}
