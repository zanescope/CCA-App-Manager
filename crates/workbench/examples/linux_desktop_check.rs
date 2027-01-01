//! Synthetic data only. Run with scripts/check-linux-desktop.py on an isolated bus.
#[cfg(target_os = "linux")]
fn main() {
    use workbench::{configure_linux_store, CredentialVault, SystemVault};
    let mut args = std::env::args_os().skip(1);
    let dir = std::path::PathBuf::from(args.next().expect("private data root"));
    assert!(dir.is_absolute() && dir.join("fixture-owner").is_file());
    assert_eq!(
        std::env::var_os("XDG_DATA_HOME").as_deref(),
        Some(dir.as_os_str())
    );
    assert!(std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some());
    let mount = std::path::PathBuf::from(args.next().expect("mounted AppImage"));
    assert_eq!(
        adapter_antigravity::linux_install::kind(&mount),
        "linux-appimage"
    );
    assert!(mount.join("usr/bin/cca-app-manager").is_file());
    assert_eq!(configure_linux_store("status").unwrap(), "system");
    assert_eq!(configure_linux_store("unlock").unwrap(), "unlocked");
    assert!(configure_linux_store("enableLocal").is_err());
    let id = format!("fixture-{}", uuid::Uuid::new_v4().simple());
    assert!(SystemVault.get(&id).unwrap().is_none());
    SystemVault.put(&id, b"synthetic value").unwrap();
    assert_eq!(
        SystemVault.get(&id).unwrap().unwrap().as_slice(),
        b"synthetic value"
    );
    SystemVault.remove(&id).unwrap();
    assert!(SystemVault.get(&id).unwrap().is_none());
    // Simultaneous reads on different slots mirror the connections page.
    // Keep the service live through publication, read-back and deletion.
    let ready = std::sync::Barrier::new(4);
    std::thread::scope(|scope| {
        for index in 0..4 {
            let ready = &ready;
            let slot = format!("{id}-{index}");
            scope.spawn(move || {
                ready.wait();
                assert!(SystemVault.get(&slot).unwrap().is_none());
                let value = format!("fixture payload {index}");
                SystemVault.put(&slot, value.as_bytes()).unwrap();
                assert_eq!(
                    SystemVault.get(&slot).unwrap().unwrap().as_slice(),
                    value.as_bytes()
                );
                SystemVault.remove(&slot).unwrap();
                assert!(SystemVault.get(&slot).unwrap().is_none());
            });
        }
    });
    assert!(!dir.join("CCA-Shared-State/linux-vault").exists());
    println!("AppImage mount classification and isolated Secret Service passed");
}
#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("This desktop check requires Linux.");
}
