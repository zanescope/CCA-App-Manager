//! Read-only guard for the OS policy sources that can override Claude's local configLibrary.
use crate::ConnectionError;

// Anthropic documents these exceptions under "Update keys and managed precedence".
fn permits_local_inference(keys: &[String]) -> bool {
    keys.iter().all(|key| {
        matches!(
            key.as_str(),
            "disableAutoUpdates"
                | "autoUpdaterEnforcementHours"
                | "installedUpdateEnforcementEnabled"
                | "installedUpdateEnforcementHours"
                | "updateViaUpdatesHost"
                | "releaseChannel"
                | "relaunchEnforcementHours"
                | "configRecheckIntervalMinutes"
                | "egressProxyUrl"
                | "egressProxyPacUrl"
                | "disableWslSessions"
                | "claudeCodeProcessWrapperEnabled"
                | "organizationAnnouncement"
                | "deploymentLogo"
                | "remoteFileDownloads"
        )
    })
}

/// Machine policy takes precedence over per-user policy. Never expose policy values to a caller.
pub fn require_local_desktop_configuration() -> Result<(), ConnectionError> {
    let keys = platform::effective_keys()?;
    if permits_local_inference(&keys) {
        Ok(())
    } else {
        Err(ConnectionError::ManagedDesktop)
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::ptr;
    use windows_sys::Win32::{
        Foundation::{
            ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_ITEMS, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS,
        },
        System::Registry::{
            RegCloseKey, RegEnumValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE,
            KEY_QUERY_VALUE, KEY_WOW64_64KEY, REG_DWORD, REG_EXPAND_SZ, REG_SZ,
        },
    };

    struct Key(HKEY);
    impl Drop for Key {
        fn drop(&mut self) {
            // SAFETY: successful RegOpenKeyExW yielded this unique open handle.
            unsafe {
                RegCloseKey(self.0);
            }
        }
    }

    fn keys(hive: HKEY) -> Result<Option<Vec<String>>, ConnectionError> {
        let path: Vec<u16> = r"SOFTWARE\Policies\Claude"
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let mut handle = ptr::null_mut();
        // SAFETY: null-terminated path and valid writable handle pointer.
        let status = unsafe {
            RegOpenKeyExW(
                hive,
                path.as_ptr(),
                0,
                KEY_QUERY_VALUE | KEY_WOW64_64KEY,
                &mut handle,
            )
        };
        match status {
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => return Ok(None),
            ERROR_SUCCESS => (),
            _ => return Err(ConnectionError::ManagedDesktop),
        }
        let key = Key(handle);
        let mut present = false;
        let mut names = Vec::new();
        let mut name = vec![0u16; 16384]; // Win32 maximum value-name length plus its terminator.
        for i in 0..u32::MAX {
            let mut len = name.len() as u32;
            let mut kind = 0;
            // SAFETY: only the value name and type are requested. No value data is read.
            let status = unsafe {
                RegEnumValueW(
                    key.0,
                    i,
                    name.as_mut_ptr(),
                    &mut len,
                    ptr::null(),
                    &mut kind,
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            };
            match status {
                ERROR_NO_MORE_ITEMS => return Ok(present.then_some(names)),
                ERROR_SUCCESS => (),
                _ => return Err(ConnectionError::ManagedDesktop),
            }
            if matches!(kind, REG_DWORD | REG_SZ | REG_EXPAND_SZ) {
                present = true;
                // An unnamed value and REG_EXPAND_SZ select the hive but supply no usable setting.
                if len != 0 && kind != REG_EXPAND_SZ {
                    names.push(
                        String::from_utf16(&name[..len as usize])
                            .map_err(|_| ConnectionError::ManagedDesktop)?,
                    );
                }
            }
        }
        Err(ConnectionError::ManagedDesktop)
    }
    pub(super) fn effective_keys() -> Result<Vec<String>, ConnectionError> {
        match keys(HKEY_LOCAL_MACHINE)? {
            Some(keys) => Ok(keys),
            None => Ok(keys(HKEY_CURRENT_USER)?.unwrap_or_default()),
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod platform {
    use super::*;
    use serde::de::IgnoredAny;
    use std::{collections::BTreeMap, fs::File, io::ErrorKind, path::Path};

    fn keys(path: &Path) -> Result<Option<Vec<String>>, ConnectionError> {
        let file = match File::open(path) {
            Ok(f) => f,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(ConnectionError::ManagedDesktop),
        };
        if !file
            .metadata()
            .map_err(|_| ConnectionError::ManagedDesktop)?
            .is_file()
        {
            return Err(ConnectionError::ManagedDesktop);
        }
        // The parser skips each value, including inference credentials and nested headers.
        #[cfg(target_os = "linux")]
        let parsed: BTreeMap<String, IgnoredAny> =
            serde_json::from_reader(file).map_err(|_| ConnectionError::ManagedDesktop)?;
        #[cfg(target_os = "macos")]
        let parsed: BTreeMap<String, IgnoredAny> =
            plist::from_reader(file).map_err(|_| ConnectionError::ManagedDesktop)?;
        Ok(Some(parsed.into_keys().collect()))
    }

    #[cfg(target_os = "linux")]
    pub(super) fn effective_keys() -> Result<Vec<String>, ConnectionError> {
        Ok(keys(Path::new("/etc/claude-desktop/managed-settings.json"))?.unwrap_or_default())
    }

    #[cfg(target_os = "macos")]
    pub(super) fn effective_keys() -> Result<Vec<String>, ConnectionError> {
        use core_foundation::{
            base::TCFType,
            string::{CFString, CFStringRef},
        };
        #[link(name = "Foundation", kind = "framework")]
        extern "C" {
            fn NSUserName() -> CFStringRef;
        }
        const FILE: &str = "com.anthropic.claudefordesktop.plist";
        let root = Path::new("/Library/Managed Preferences");
        if let Some(names) = keys(&root.join(FILE))? {
            if !names.is_empty() {
                return Ok(names);
            }
        }
        // SAFETY: NSUserName returns a borrowed NSString, toll-free bridged with CFString.
        let name = unsafe { NSUserName() };
        if name.is_null() {
            return Err(ConnectionError::ManagedDesktop);
        }
        let name = unsafe { CFString::wrap_under_get_rule(name) }.to_string();
        if !matches!(
            Path::new(&name).components().collect::<Vec<_>>().as_slice(),
            [std::path::Component::Normal(_)]
        ) {
            return Err(ConnectionError::ManagedDesktop);
        }
        Ok(keys(&root.join(name).join(FILE))?.unwrap_or_default())
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
mod platform {
    pub(super) fn effective_keys() -> Result<Vec<String>, super::ConnectionError> {
        Err(super::ConnectionError::ManagedDesktop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn managed_routing_or_unknown_policy_blocks_local_switches_but_update_proxy_only_allows_them() {
        assert!(permits_local_inference(&[]));
        assert!(permits_local_inference(&[
            "releaseChannel".into(),
            "egressProxyUrl".into()
        ]));
        for key in [
            "deploymentMode",
            "inferenceProvider",
            "bootstrapUrl",
            "disableDeploymentModeChooser",
            "unknownFuturePolicy",
        ] {
            assert!(!permits_local_inference(&[
                "disableAutoUpdates".into(),
                key.into()
            ]));
        }
    }
}
