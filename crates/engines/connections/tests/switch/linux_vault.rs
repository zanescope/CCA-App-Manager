use std::collections::BTreeSet;

use connections::vault::SystemVault;
use tx_engine::{fault_injection, CrashPoint};

use super::*;

#[derive(Default)]
struct DisposableVault(Mutex<BTreeSet<String>>);

impl CredentialVault for DisposableVault {
    fn get(&self, id: &str) -> Result<Option<SecretBytes>, ConnectionError> {
        SystemVault.get(id)
    }

    fn put(&self, id: &str, bytes: &[u8]) -> Result<(), ConnectionError> {
        self.0.lock().unwrap().insert(id.to_owned());
        SystemVault.put(id, bytes)
    }

    fn remove(&self, id: &str) -> Result<(), ConnectionError> {
        SystemVault.remove(id)
    }
}

impl Drop for DisposableVault {
    fn drop(&mut self) {
        for id in self.0.get_mut().unwrap().iter() {
            let _ = SystemVault.remove(id);
        }
    }
}

#[test]
#[ignore = "requires an unlocked Linux Secret Service; uses disposable credential entries"]
fn native_linux_vault_recovers_claude_desktop_switch_and_restores_official_files() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    let client = Client::ClaudeDesktop;
    let desktop_bytes =
        br#"{ "deploymentMode": "1p", "mcpServers": {"mine":{"command":"local"}} }"#;
    let history_bytes = b"{\"id\":\"original\",\"title\":\"Synthetic history\"}\n";
    let cookie_bytes = b"\0fixture-official-cookies\xff";
    let desktop = fixture_file(&f.home, "claude_desktop_config.json", desktop_bytes);
    let history = fixture_file(
        &f.home,
        "local-agent-mode-sessions/session-index.jsonl",
        history_bytes,
    );
    let cookies = fixture_file(&f.home, "Network/Cookies", cookie_bytes);
    let vault = DisposableVault::default();
    let engine = ConnectionEngine {
        vault: &vault,
        ..f.engine()
    };
    let candidate = profile();
    let target = Selection::Provider(&candidate, KEY);
    let preview = engine.preview(&f.home, client, target).unwrap();
    assert_eq!((preview.from, preview.to), (Slot::Official, Slot::Provider));
    assert_no_secret(&serde_json::to_vec(&preview).unwrap());
    assert_file(&desktop, desktop_bytes);
    assert!(vault.0.lock().unwrap().is_empty());

    let interrupted = fault_injection::with(CrashPoint::AfterTerminalBeforeAudit, || {
        engine.confirm(&f.home, client, target, &preview.confirmation, CLOSED)
    });
    assert!(interrupted.is_err());
    assert!(engine.status(&f.home, client).unwrap().recovery_pending);
    check_public_state(f.shared.base_dir());
    assert!(!vault.0.lock().unwrap().is_empty());

    let reopened = ConnectionEngine {
        vault: &vault,
        ..f.engine()
    };
    assert_eq!(
        reopened.recover(&f.home, client, CLOSED).unwrap(),
        Slot::Provider
    );
    assert!(!reopened.status(&f.home, client).unwrap().recovery_pending);
    let active = json_file(&f.home.join("configLibrary/_meta.json"));
    let id = active["appliedId"].as_str().unwrap();
    let configured = json_file(&f.home.join("configLibrary").join(format!("{id}.json")));
    assert_eq!(configured["inferenceGatewayApiKey"], KEY);

    for (target, slot) in [
        (official(), Slot::Official),
        (Selection::SavedProvider, Slot::Provider),
        (official(), Slot::Official),
    ] {
        let preview = reopened.preview(&f.home, client, target).unwrap();
        assert_eq!(
            reopened
                .confirm(&f.home, client, target, &preview.confirmation, CLOSED)
                .unwrap(),
            slot
        );
        assert_file(&history, history_bytes);
        assert_file(&cookies, cookie_bytes);
        if slot == Slot::Official {
            assert_file(&desktop, desktop_bytes);
        }
    }
    check_public_state(f.shared.base_dir());
    for record in f.audit.0.borrow().iter() {
        assert_no_secret(&serde_json::to_vec(record).unwrap());
    }
}
