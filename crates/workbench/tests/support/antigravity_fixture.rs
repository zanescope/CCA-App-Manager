use asar_core::fixture::AsarFixtureBuilder;

pub fn antigravity_asar(version: &str) -> Vec<u8> {
    let mut builder = AsarFixtureBuilder::new();
    builder
        .add_text("package.json", format!(r#"{{"main":"dist/main.js","version":"{version}"}}"#))
        .add_text(
            "dist/preload.js",
            "const electron_1 = require('electron');\nelectron_1.contextBridge.exposeInMainWorld('electronNative', {});\n",
        )
        .add_text(
            "dist/languageServer.js",
            "async function startLanguageServer() {\n    const env = { ...process.env, ...loginShellEnv };\n}\nasync function startAndMonitorLanguageServer(port, csrf, options = {}) {\n    return startLanguageServer();\n}\nasync function killLanguageServer() {}\n",
        )
        .add_text(
            "dist/main.js",
            "const electron = require('electron');\nconst path = require('path');\nconst tray_1 = require('./tray');\nconst languageServer_1 = require('./languageServer');\nnew electron.BrowserWindow({ webPreferences: { preload: path.join(__dirname, 'preload.js') } });\n    (0, updater_1.initAutoUpdater)(HEADLESS, settingsService);\n    hasStartedMainApplication = true;\n",
        )
        .add_text(
            "dist/tray.js",
            "exports.insertTrayMenuItem = insertTrayMenuItem;\nfunction insertTrayMenuItem() {}\n",
        );
    builder.build_bytes().unwrap().0
}
