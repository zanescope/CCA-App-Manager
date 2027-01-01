//! A missing system service permits consent. A broken connection does not.
#![cfg(target_os = "linux")]

use connections::vault::configure_linux_store;
use std::{os::unix::net::UnixListener, path::PathBuf, process::Command};

#[test]
fn consent_distinguishes_absence_from_interrupted_service() {
    const CHILD: &str = "CCA_TEST_VAULT_PRIVATE_ROOT";
    if let Some(dir) = std::env::var_os(CHILD) {
        let root = PathBuf::from(dir);
        assert_eq!(
            std::env::var_os("XDG_DATA_HOME").as_deref(),
            Some(root.as_os_str())
        );
        assert!(root.join("test-owner").is_file());
        let vault = root.join("CCA-Shared-State/linux-vault");
        assert_eq!(configure_linux_store("status").unwrap(), "system");
        assert!(!vault.exists());
        if root.join("bus").exists() {
            assert!(configure_linux_store("enableLocal").is_err());
            assert!(!vault.exists());
        } else {
            assert_eq!(configure_linux_store("enableLocal").unwrap(), "local");
            assert!(vault.join("enabled").is_file());
        }
        return;
    }
    for interrupted in [true, false] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::write(dir.join("test-owner"), []).unwrap();
        let peer = interrupted.then(|| {
            let socket = UnixListener::bind(dir.join("bus")).unwrap();
            std::thread::spawn(move || {
                socket.set_nonblocking(true).unwrap();
                for _ in 0..500 {
                    match socket.accept() {
                        Ok(_) => return,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(std::time::Duration::from_millis(20));
                        }
                        Err(e) => panic!("fixture socket failed: {e}"),
                    }
                }
                panic!("no bus client");
            })
        });
        let status = Command::new(std::env::current_exe().unwrap())
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .env("XDG_RUNTIME_DIR", dir)
            .env("XDG_DATA_HOME", dir)
            .env("HOME", dir)
            .env(CHILD, dir)
            .arg("--exact")
            .arg("consent_distinguishes_absence_from_interrupted_service")
            .status()
            .unwrap();
        assert!(status.success(), "interrupted={interrupted}");
        if let Some(peer) = peer {
            peer.join().unwrap();
        }
    }
}
