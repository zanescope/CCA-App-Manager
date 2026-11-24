fn main() {
    tauri_build::build();
    // Tauri embeds this dependency for the desktop binary. The IPC test executable
    // also imports TaskDialogIndirect, which only common controls v6 exports.
    if std::env::var("TARGET").is_ok_and(|t| t.ends_with("windows-msvc")) {
        println!("cargo:rustc-link-arg-tests=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-tests=/MANIFESTDEPENDENCY:type='win32' name='Microsoft.Windows.Common-Controls' version='6.0.0.0' processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'");
    }
}
