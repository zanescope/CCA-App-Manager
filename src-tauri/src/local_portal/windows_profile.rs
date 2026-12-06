//! Retire the local status page's private WebView2 user data folder after native release.
use std::cell::RefCell;
use std::io::ErrorKind;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tauri::{AppHandle, ExitRequestApi, Manager, Runtime, WebviewWindow};
use webview2_com::{
    BrowserProcessExitedEventHandler, Microsoft::Web::WebView2::Win32::ICoreWebView2Environment5,
};
use windows_core::Interface;

const RELEASE_TIMEOUT: Duration = Duration::from_secs(10);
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

#[derive(Default, PartialEq, Debug)]
enum State {
    #[default]
    Unavailable,
    Watching,
    Waiting(i32),
    Released,
    TimedOut,
}

impl State {
    fn request_exit(&mut self, code: i32) -> ExitDecision {
        match *self {
            Self::Watching => {
                *self = Self::Waiting(code);
                ExitDecision::StartWaiting
            }
            Self::Waiting(_) => ExitDecision::KeepWaiting,
            _ => ExitDecision::Proceed,
        }
    }

    fn released(&mut self) -> Option<i32> {
        match std::mem::replace(self, Self::Released) {
            Self::Waiting(code) => Some(code),
            _ => None,
        }
    }

    fn time_out(&mut self) -> Option<i32> {
        let Self::Waiting(code) = *self else {
            return None;
        };
        *self = Self::TimedOut;
        Some(code)
    }
}

#[derive(PartialEq, Debug)]
enum ExitDecision {
    Proceed,
    StartWaiting,
    KeepWaiting,
}

#[derive(Clone, Default)]
pub(super) struct BrowserRelease(Arc<Mutex<State>>);

impl BrowserRelease {
    pub(super) fn watch<R: Runtime>(&self, app: &AppHandle<R>, window: &WebviewWindow<R>) {
        let app = app.clone();
        let state = Arc::clone(&self.0);
        let registered = window.with_webview(move |view| {
            let Ok(environment) = view.environment().cast::<ICoreWebView2Environment5>() else {
                eprintln!("The local status page could not watch WebView2 profile release.");
                return;
            };
            let callback_state = Arc::clone(&state);
            let callback = BrowserProcessExitedEventHandler::create(Box::new(move |_, _| {
                let code = callback_state.lock().unwrap().released();
                if let Some(code) = code {
                    app.exit(code);
                }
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
        let decision = self.0.lock().unwrap().request_exit(code.unwrap_or(0));
        if decision == ExitDecision::Proceed {
            return;
        }
        api.prevent_exit();
        if decision == ExitDecision::KeepWaiting {
            return;
        }
        // An explicit exit can arrive before the window has closed its controller.
        if code.is_some() {
            if let Some(window) = app.get_webview_window(super::LABEL) {
                let _ = window.close();
            }
        }
        let app = app.clone();
        let state = Arc::clone(&self.0);
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(RELEASE_TIMEOUT).await;
            let code = state.lock().unwrap().time_out();
            if let Some(code) = code {
                app.exit(code);
            }
        });
    }

    pub(super) fn clean(&self, directory: &mut tempfile::TempDir) {
        // This function owns deletion, including the decision to leave an in-use profile alone.
        directory.disable_cleanup(true);
        if !matches!(
            *self.0.lock().unwrap(),
            State::Released | State::Unavailable
        ) {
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

    #[test]
    fn browser_event_releases_a_pending_exit_once_with_its_original_code() {
        let mut state = State::Watching;
        assert_eq!(state.request_exit(7), ExitDecision::StartWaiting);
        assert_eq!(state.request_exit(0), ExitDecision::KeepWaiting);
        assert_eq!(state.released(), Some(7));
        assert_eq!(state.time_out(), None);
        assert_eq!(state.request_exit(7), ExitDecision::Proceed);
    }

    #[test]
    fn timed_out_browser_never_loses_its_in_use_profile() {
        let mut profile = tempfile::tempdir().unwrap();
        let path = profile.path().to_path_buf();
        let state = BrowserRelease(Arc::new(Mutex::new(State::Waiting(0))));
        assert_eq!(state.0.lock().unwrap().time_out(), Some(0));
        state.clean(&mut profile);
        assert!(path.is_dir());
        std::fs::remove_dir(path).unwrap();
    }
}
