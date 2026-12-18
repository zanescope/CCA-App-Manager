//! A user-invoked Windows Default Apps candidate, scoped to this edition.
//! Never write the protocol's default handler or another application's registration.
use crate::flavor::BuildFlavor;
use std::{io, path::Path, ptr};
use windows_sys::Win32::UI::{
    Shell::{
        AssocQueryStringW, SHChangeNotify, ShellExecuteW, ASSOCF_IS_PROTOCOL, ASSOCSTR_PROGID,
        SHCNE_ASSOCCHANGED, SHCNF_IDLIST,
    },
    WindowsAndMessaging::SW_SHOWNORMAL,
};
use winreg::{
    enums::{HKEY_CLASSES_ROOT, HKEY_CURRENT_USER, REG_CREATED_NEW_KEY},
    RegKey,
};

const REGISTERED_APPS: &str = r"Software\RegisteredApplications";
const SCHEME: &str = "ccswitch";

fn program_id(flavor: &BuildFlavor) -> String {
    let digest = workbench::sha256_hex(flavor.flavor_id.as_bytes());
    format!("CCA.Import.{}", &digest[..16])
}

fn capabilities_path(id: &str) -> String {
    format!(r"Software\CCA-App-Manager\{id}\Capabilities")
}

// Windows lists known link types in Settings. On a machine without CC Switch,
// declare the missing type only, with no shell verb or default application.
fn ensure_link_type(user: &RegKey) -> io::Result<()> {
    match RegKey::predef(HKEY_CLASSES_ROOT).open_subkey(SCHEME) {
        Ok(_) => return Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let (key, disposition) = user.create_subkey(format!(r"Software\Classes\{SCHEME}"))?;
    if let REG_CREATED_NEW_KEY = disposition {
        key.set_value("", &"URL:CC Switch")?;
        key.set_value("URL Protocol", &"")?;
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

pub(super) fn is_default(flavor: &BuildFlavor) -> bool {
    let mut value = [0_u16; 256];
    let mut length = value.len() as u32;
    // SAFETY: the scheme is a constant, and length is the buffer's capacity in UTF-16 units.
    let result = unsafe {
        AssocQueryStringW(
            ASSOCF_IS_PROTOCOL,
            ASSOCSTR_PROGID,
            windows_sys::core::w!("ccswitch"),
            ptr::null(),
            value.as_mut_ptr(),
            &mut length,
        )
    };
    result == 0
        && String::from_utf16_lossy(&value)
            .trim_end_matches('\0')
            .eq_ignore_ascii_case(&program_id(flavor))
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

pub(super) fn choose_default(flavor: &BuildFlavor) -> io::Result<()> {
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
    ensure_link_type(&user)?;
    // Retire only the obsolete alias belonging to this exact edition.
    if !name.eq_ignore_ascii_case(&id)
        && registered_path(&apps, &id)?.is_some_and(|path| path.eq_ignore_ascii_case(&caps))
    {
        apps.delete_value(&id)?;
    }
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
}
