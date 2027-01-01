//! A user-invoked Windows Default Apps candidate, scoped to this edition.
//! Never write the protocol's default handler or another application's registration.
use crate::flavor::BuildFlavor;
use std::{io, path::Path, ptr};
use windows_sys::Win32::UI::{
    Shell::{
        AssocQueryStringW, SHChangeNotify, ShellExecuteW, ASSOCF_IS_PROTOCOL, ASSOCSTR,
        ASSOCSTR_EXECUTABLE, ASSOCSTR_PROGID, SHCNE_ASSOCCHANGED, SHCNF_IDLIST,
    },
    WindowsAndMessaging::SW_SHOWNORMAL,
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0},
    System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject},
};
use winreg::{
    enums::{HKEY_CLASSES_ROOT, HKEY_CURRENT_USER, REG_CREATED_NEW_KEY},
    RegKey,
};

const REGISTERED_APPS: &str = r"Software\RegisteredApplications";
const SCHEME: &str = "ccswitch";
const DECLARED_BY: &str = "CCA-App-Manager.DeclaredBy";

fn program_id(flavor: &BuildFlavor) -> String {
    let digest = workbench::flavor_state_id(&flavor.flavor_id);
    format!("CCA.Import.{}", &digest[..16])
}

fn capabilities_path(id: &str) -> String {
    format!(r"Software\CCA-App-Manager\{id}\Capabilities")
}

// Windows lists known link types in Settings. On a machine without CC Switch,
// declare the missing type only, with no shell verb or default application.
fn ensure_link_type(user: &RegKey, id: &str) -> io::Result<()> {
    match RegKey::predef(HKEY_CLASSES_ROOT).open_subkey(SCHEME) {
        Ok(_) => return Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let (key, disposition) = user.create_subkey(format!(r"Software\Classes\{SCHEME}"))?;
    if let REG_CREATED_NEW_KEY = disposition {
        key.set_value("", &"URL:CC Switch")?;
        key.set_value("URL Protocol", &"")?;
        key.set_value(DECLARED_BY, &id)?;
    }
    Ok(())
}

fn registered_path(apps: &RegKey, name: &str) -> io::Result<Option<String>> {
    match apps.get_value(name) {
        Ok(path) => Ok(Some(path)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

// Registration, withdrawal and the edition preference form one operation.
// All editions also share the optional empty protocol declaration.
pub(super) struct RegistrationLock(HANDLE);

impl Drop for RegistrationLock {
    fn drop(&mut self) {
        // SAFETY: only a successful wait constructs this thread-bound guard.
        unsafe {
            ReleaseMutex(self.0);
            CloseHandle(self.0);
        }
    }
}

pub(super) fn lock() -> io::Result<RegistrationLock> {
    // SAFETY: constant name, default security and no borrowed pointers.
    unsafe {
        let handle = CreateMutexW(
            ptr::null(),
            0,
            windows_sys::core::w!("Local\\CCA-App-Manager.CCSwitch.Registration"),
        );
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        match WaitForSingleObject(handle, 5000) {
            WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(RegistrationLock(handle)),
            _ => {
                CloseHandle(handle);
                Err(io::ErrorKind::WouldBlock.into())
            }
        }
    }
}

fn association(field: ASSOCSTR) -> Option<String> {
    let mut value = vec![0_u16; 32768];
    let mut length = value.len() as u32;
    // SAFETY: the scheme is a constant, and length is the buffer's capacity in UTF-16 units.
    let result = unsafe {
        AssocQueryStringW(
            ASSOCF_IS_PROTOCOL,
            field,
            windows_sys::core::w!("ccswitch"),
            ptr::null(),
            value.as_mut_ptr(),
            &mut length,
        )
    };
    (result == 0).then(|| {
        String::from_utf16_lossy(&value)
            .trim_end_matches('\0')
            .to_owned()
    })
}

fn same_executable(path: &str, exe: &Path) -> bool {
    use workbench::claude_protocol::normalize_exe_compare_key;
    exe.to_str().is_some_and(|current| {
        normalize_exe_compare_key(current) == normalize_exe_compare_key(path)
    })
}

pub(super) fn is_default(flavor: &BuildFlavor) -> bool {
    association(ASSOCSTR_PROGID).is_some_and(|id| id.eq_ignore_ascii_case(&program_id(flavor)))
        && std::env::current_exe().is_ok_and(|exe| {
            association(ASSOCSTR_EXECUTABLE).is_some_and(|path| same_executable(&path, &exe))
        })
}

fn command_path(value: &str) -> Option<&str> {
    value
        .strip_prefix('"')?
        .strip_suffix(r#"" "%1""#)
        .filter(|path| Path::new(path).is_absolute() && !path.contains('"'))
}

fn check_command(value: &str, exe: &Path, known_candidate: bool) -> io::Result<()> {
    if let Some(path) = command_path(value) {
        if same_executable(path, exe) || (known_candidate && !Path::new(path).try_exists()?) {
            return Ok(());
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

// A different live copy shares the edition preference and ProgID. It must
// withdraw its own registration before we can repoint that association.
pub(super) fn check_owner(flavor: &BuildFlavor) -> io::Result<()> {
    let user = RegKey::predef(HKEY_CURRENT_USER);
    let id = program_id(flavor);
    let cmd = format!(r"Software\Classes\{id}\shell\open\command");
    let value: String = match user.open_subkey(cmd).and_then(|key| key.get_value("")) {
        Ok(value) => value,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let caps = capabilities_path(&id);
    let known = existing(&user, REGISTERED_APPS, flavor.branding.app_name.trim())?
        == Some(caps.clone())
        && existing(&user, &format!(r"{caps}\URLAssociations"), SCHEME)?.as_deref() == Some(&id)
        && command_path(&value).is_some_and(|path| {
            existing(&user, &caps, "ApplicationIcon").ok().flatten()
                == Some(format!(r#""{path}",0"#))
        });
    check_command(&value, &std::env::current_exe()?, known)
}

fn register_candidate(
    flavor: &BuildFlavor,
    exe: &Path,
    mut put: impl FnMut(&str, &str, &str) -> io::Result<()>,
) -> io::Result<String> {
    let path = exe
        .to_str()
        .filter(|path| exe.is_absolute() && !path.contains(['"', '\0']))
        .ok_or(io::ErrorKind::InvalidInput)?;
    let id = program_id(flavor);
    let class = format!(r"Software\Classes\{id}");
    let capabilities = capabilities_path(&id);
    let name = flavor.branding.app_name.trim();
    if name.is_empty() || name.chars().any(char::is_control) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let icon = format!(r#""{path}",0"#);
    put(&class, "", &format!("URL:{name}"))?;
    put(&class, "URL Protocol", "")?;
    put(&format!(r"{class}\DefaultIcon"), "", &icon)?;
    let application = format!(r"{class}\Application");
    put(&application, "ApplicationName", name)?;
    put(&application, "ApplicationIcon", &icon)?;
    put(
        &format!(r"{class}\shell\open\command"),
        "",
        &format!(r#""{path}" "%1""#),
    )?;
    put(&capabilities, "ApplicationName", name)?;
    put(&capabilities, "ApplicationIcon", &icon)?;
    put(
        &capabilities,
        "ApplicationDescription",
        "确认后将 CC Switch 供应商配置和密钥保存到本机，不自动应用",
    )?;
    put(&format!(r"{capabilities}\URLAssociations"), SCHEME, &id)?;
    // The registration name must agree with ApplicationName. The stable ProgID
    // is only the association target, not the registeredAppUser query value.
    put(REGISTERED_APPS, name, &capabilities)?;
    let encoded: String = url::form_urlencoded::byte_serialize(name.as_bytes()).collect();
    Ok(format!(
        "ms-settings:defaultapps?registeredAppUser={}",
        encoded.replace('+', "%20")
    ))
}

// Match the registration actually emitted for this executable. A second
// copy of the same edition can have taken ownership since we installed.
fn owned_registration(
    flavor: &BuildFlavor,
    exe: &Path,
    mut read: impl FnMut(&str, &str) -> io::Result<Option<String>>,
) -> io::Result<Vec<(String, String, String)>> {
    let id = program_id(flavor);
    let cmd = format!(r"Software\Classes\{id}\shell\open\command");
    let mut matched = Vec::new();
    let mut owns_command = false;
    register_candidate(flavor, exe, |key, field, expected| {
        let Some(current) = read(key, field)? else {
            return Ok(());
        };
        if current == expected
            || (key == cmd && command_path(&current).is_some_and(|path| same_executable(path, exe)))
        {
            if key == cmd {
                owns_command = true;
            }
            matched.push((key.to_string(), field.to_string(), current));
        }
        Ok(())
    })?;
    if !owns_command {
        matched.clear();
    }
    Ok(matched)
}

fn existing(user: &RegKey, path: &str, field: &str) -> io::Result<Option<String>> {
    match user
        .open_subkey(path)
        .and_then(|key| key.get_raw_value(field))
    {
        Ok(raw) if raw.vtype == winreg::enums::REG_SZ => {
            use winreg::types::FromRegValue;
            String::from_reg_value(&raw).map(Some)
        }
        Ok(_) => Ok(None),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

// Never delete a tree. Keys and values we don't recognize must survive.
fn prune_empty(user: &RegKey, path: &str) -> io::Result<()> {
    match user.open_subkey(path) {
        Ok(key) => {
            let info = key.query_info()?;
            if info.sub_keys == 0 && info.values == 0 {
                user.delete_subkey(path)?;
            }
            Ok(())
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn next_declarer(user: &RegKey, retiring: &str) -> io::Result<Option<String>> {
    let apps = match user.open_subkey(REGISTERED_APPS) {
        Ok(key) => key,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    for entry in apps.enum_values() {
        let (name, _) = entry?;
        let Some(path) = existing(user, REGISTERED_APPS, &name)? else {
            continue;
        };
        let Some(id) = path
            .strip_prefix("Software\\CCA-App-Manager\\")
            .and_then(|p| p.strip_suffix("\\Capabilities"))
        else {
            continue;
        };
        if id != retiring
            && id.strip_prefix("CCA.Import.").is_some_and(|suffix| {
                suffix.len() == 16 && suffix.bytes().all(|b| b.is_ascii_hexdigit())
            })
            && existing(user, &format!(r"{path}\URLAssociations"), SCHEME)?.as_deref() == Some(id)
            && existing(
                user,
                &format!(r"Software\Classes\{id}\shell\open\command"),
                "",
            )?
            .as_deref()
            .and_then(command_path)
            .is_some()
        {
            return Ok(Some(id.to_owned()));
        }
    }
    Ok(None)
}

fn withdraw(user: &RegKey, flavor: &BuildFlavor, exe: &Path) -> io::Result<()> {
    use winreg::enums::{KEY_READ, KEY_SET_VALUE};
    let id = program_id(flavor);
    let class = format!(r"Software\Classes\{id}");
    let caps = capabilities_path(&id);
    let mut plan = owned_registration(flavor, exe, |key, name| existing(user, key, name))?;
    if plan.is_empty() {
        return Ok(());
    }
    // Remove the command last so an interrupted cleanup can still be retried.
    let cmd = format!(r"{class}\shell\open\command");
    plan.sort_by_key(|(path, _, _)| path == &cmd);
    let shell = format!(r"{class}\shell");
    let open = format!(r"{shell}\open");
    let mut keys = vec![
        class,
        caps,
        shell,
        open,
        format!(r"Software\CCA-App-Manager\{id}"),
    ];
    for (path, name, expected) in plan {
        let key = user.open_subkey_with_flags(&path, KEY_READ | KEY_SET_VALUE)?;
        if existing(user, &path, &name)?.as_deref() == Some(expected.as_str()) {
            key.delete_value(&name)?;
        }
        if path != REGISTERED_APPS {
            keys.push(path);
        }
    }
    keys.sort_by_cached_key(|key| std::cmp::Reverse(key.len()));
    keys.dedup();
    for key in keys {
        prune_empty(user, &key)?;
    }
    // Only an empty protocol declaration created by this edition is ours.
    // A foreign shell verb, extra data, or any unmarked declaration wins.
    let link = r"Software\Classes\ccswitch";
    if existing(user, link, DECLARED_BY)?.as_deref() == Some(id.as_str()) {
        let key = user.open_subkey_with_flags(link, KEY_READ | KEY_SET_VALUE)?;
        let info = key.query_info()?;
        if info.sub_keys == 0
            && info.values == 3
            && existing(user, link, "")?.as_deref() == Some("URL:CC Switch")
            && existing(user, link, "URL Protocol")?.as_deref() == Some("")
        {
            if let Some(next) = next_declarer(user, &id)? {
                return key.set_value(DECLARED_BY, &next);
            }
            key.delete_value("URL Protocol")?;
            key.delete_value("")?;
        }
        key.delete_value(DECLARED_BY)?;
        prune_empty(user, link)?;
    }
    Ok(())
}

pub(super) fn release(_lock: &RegistrationLock, flavor: &BuildFlavor) -> io::Result<()> {
    let user = RegKey::predef(HKEY_CURRENT_USER);
    let result = withdraw(&user, flavor, &std::env::current_exe()?);
    // SAFETY: this notification has no item payload.
    unsafe {
        SHChangeNotify(
            SHCNE_ASSOCCHANGED as i32,
            SHCNF_IDLIST,
            ptr::null(),
            ptr::null(),
        )
    };
    result
}

pub(super) fn register(_lock: &RegistrationLock, flavor: &BuildFlavor) -> io::Result<String> {
    check_owner(flavor)?;
    let user = RegKey::predef(HKEY_CURRENT_USER);
    let apps = user.create_subkey(REGISTERED_APPS)?.0;
    let id = program_id(flavor);
    let caps = capabilities_path(&id);
    let name = flavor.branding.app_name.trim();
    if registered_path(&apps, name)?.is_some_and(|path| !path.eq_ignore_ascii_case(&caps)) {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    let settings = register_candidate(flavor, &std::env::current_exe()?, |key, name, value| {
        user.create_subkey(key)?.0.set_value(name, &value)
    })?;
    ensure_link_type(&user, &id)?;
    // Retire only the obsolete alias belonging to this exact edition.
    if !name.eq_ignore_ascii_case(&id)
        && registered_path(&apps, &id)?.is_some_and(|path| path.eq_ignore_ascii_case(&caps))
    {
        apps.delete_value(&id)?;
    }
    Ok(settings)
}

pub(super) fn open_settings(settings: String) -> io::Result<()> {
    let uri: Vec<_> = settings.encode_utf16().chain(Some(0)).collect();
    // SAFETY: the Settings URI has a fixed prefix and an escaped registration name.
    let result = unsafe {
        SHChangeNotify(
            SHCNE_ASSOCCHANGED as i32,
            SHCNF_IDLIST,
            ptr::null(),
            ptr::null(),
        );
        ShellExecuteW(
            ptr::null_mut(),
            windows_sys::core::w!("open"),
            uri.as_ptr(),
            ptr::null(),
            ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if result as isize <= 32 {
        return Err(io::Error::other("Default Apps unavailable"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidate_uses_its_own_class_and_never_selects_a_default() {
        let mut branded = BuildFlavor::embedded().clone();
        branded.branding.app_name = "Demo 工作台 & CCA+1".into();
        let flavor = &branded;
        let exe = Path::new(r"C:\Program Files\测试\manager.exe");
        let mut entries = Vec::new();
        let settings = register_candidate(flavor, exe, |key, name, value| {
            entries.push((key.to_owned(), name.to_owned(), value.to_owned()));
            Ok(())
        })
        .unwrap();
        let id = program_id(flavor);
        assert_eq!(
            settings,
            "ms-settings:defaultapps?registeredAppUser=Demo%20%E5%B7%A5%E4%BD%9C%E5%8F%B0%20%26%20CCA%2B1"
        );
        let class = format!(r"Software\Classes\{id}");
        let caps = format!(r"Software\CCA-App-Manager\{id}\Capabilities");
        assert!(entries.iter().all(|(key, name, _)| key.starts_with(&class)
            || key.starts_with(&caps)
            || (key == REGISTERED_APPS && name == &flavor.branding.app_name)));
        assert_eq!(
            entries.last().unwrap(),
            &(
                REGISTERED_APPS.into(),
                flavor.branding.app_name.clone(),
                caps.clone()
            )
        );
        for path in [caps.clone(), format!(r"{class}\Application")] {
            assert!(entries.contains(&(
                path,
                "ApplicationName".into(),
                flavor.branding.app_name.clone()
            )));
        }
        assert!(entries.contains(&(
            format!(r"{caps}\URLAssociations"),
            "ccswitch".into(),
            id.clone()
        )));
        assert!(entries.contains(&(
            format!(r"{class}\shell\open\command"),
            String::new(),
            format!(r#""{}" "%1""#, exe.display())
        )));
        let mut other = flavor.clone();
        other.flavor_id.push_str("-other");
        assert_ne!(id, program_id(&other));
    }

    #[test]
    fn withdrawal_uses_only_exact_edition_values_and_executable() {
        use std::collections::BTreeMap;
        let flavor = BuildFlavor::embedded();
        let exe = Path::new(r"C:\Program Files\QA\cca-app-manager.exe");
        let mut values = BTreeMap::new();
        register_candidate(flavor, exe, |path, key, value| {
            values.insert((path.to_owned(), key.to_owned()), value.to_owned());
            Ok(())
        })
        .unwrap();
        let id = program_id(flavor);
        let command = (
            format!(r"Software\Classes\{id}\shell\open\command"),
            String::new(),
        );
        let scan = |exe: &Path, values: &BTreeMap<(String, String), String>| {
            owned_registration(flavor, exe, |path, key| {
                Ok(values.get(&(path.to_owned(), key.to_owned())).cloned())
            })
            .unwrap()
        };
        assert_eq!(scan(exe, &values).len(), values.len());
        assert!(scan(Path::new(r"D:\Other\cca-app-manager.exe"), &values).is_empty());
        let foreign = (
            r"Software\Classes\ccswitch\shell\open\command".to_owned(),
            String::new(),
        );
        values.insert(foreign.clone(), "cc-switch.exe".into());
        let name = (
            REGISTERED_APPS.to_owned(),
            flavor.branding.app_name.trim().to_owned(),
        );
        values.insert(name.clone(), "another registration".into());
        let plan = scan(exe, &values);
        for (key, field, _) in &plan {
            assert_ne!((key, field), (&foreign.0, &foreign.1));
            assert_ne!((key, field), (&name.0, &name.1));
        }
        assert!(plan.iter().any(|(p, _, _)| p == &command.0));
        values.insert(command, "another owner".into());
        assert!(scan(exe, &values).is_empty());
    }

    #[test]
    fn shared_progid_does_not_imply_executable_ownership() {
        let exe = std::env::current_exe().unwrap();
        let path = exe.to_str().unwrap();
        let cmd = format!(r#""{path}" "%1""#);
        let dir = tempfile::tempdir().unwrap();
        let other = dir.path().join(exe.file_name().unwrap());
        assert!(!same_executable(path, &other));
        assert!(same_executable(&path.to_ascii_uppercase(), &exe));
        assert!(check_command(&cmd, &exe, true).is_ok());
        assert!(check_command(&cmd, &other, true).is_err());
        let stale = format!(r#""{}" "%1""#, other.display());
        assert!(check_command(&stale, &exe, false).is_err());
        assert!(check_command(&stale, &exe, true).is_ok());
        assert!(check_command(&format!("{cmd} --other"), &exe, true).is_err());
    }
}
