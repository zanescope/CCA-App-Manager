//! AppKit must own the process main thread. The normal Rust test harness
//! runs tests on worker threads, so this opt-in target has its own main.
#[cfg(target_os = "macos")]
#[path = "deep_verification_webview.rs"]
mod verification;

fn main() {
    if !std::env::args().any(|arg| arg == "--run-wkwebview") {
        eprintln!("WKWebView skipped. Use --run-wkwebview in an isolated macOS GUI session.");
        return;
    }
    #[cfg(target_os = "macos")]
    verification::run_verification();
    #[cfg(not(target_os = "macos"))]
    panic!("WKWebView requires macOS");
}
