//! AppKit must own the process main thread. The normal Rust test harness
//! runs tests on worker threads, so this opt-in target has its own main.
#[cfg(target_os = "macos")]
#[path = "deep_verification_webview.rs"]
mod verification;

#[cfg(target_os = "macos")]
#[path = "support/macos_connection_webview.rs"]
mod connection;

// Exercise exactly the production Opened handler before constructing any window.
// Importing it only in the test keeps native URL delivery out of the public API.
#[cfg(target_os = "macos")]
use cca_app_manager_lib::connections;
#[cfg(target_os = "macos")]
#[path = "support/desktop_scheme.rs"]
mod desktop_scheme;
#[cfg(target_os = "macos")]
#[allow(dead_code, unused_imports)]
#[path = "../src/protocol_activation.rs"]
mod protocol_activation;

fn main() {
    #[cfg(target_os = "macos")]
    if std::env::args().any(|arg| arg == "--run-connection-webview") {
        connection::run();
        return;
    }
    if !std::env::args().any(|arg| arg == "--run-wkwebview") {
        eprintln!("WKWebView skipped. Use --run-wkwebview in an isolated macOS GUI session.");
        return;
    }
    #[cfg(target_os = "macos")]
    verification::run_verification();
    #[cfg(not(target_os = "macos"))]
    panic!("WKWebView requires macOS");
}
