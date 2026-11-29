//! Explicit user SID in the filesystem and pipe DACL (the default pipe DACL can
//! grant read access to other users). Never accept remote SMB pipe connections.
use std::{
    ffi::{c_void, OsStr},
    fs, io,
    mem::size_of,
    os::windows::{
        ffi::OsStrExt,
        fs::MetadataExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    ptr::{addr_of, null_mut},
    sync::OnceLock,
};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            GetNamedSecurityInfoW, SE_FILE_OBJECT,
        },
        GetAce, GetTokenInformation, TokenUser, ACCESS_ALLOWED_ACE, ACE_HEADER,
        DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, SECURITY_ATTRIBUTES, TOKEN_QUERY,
        TOKEN_USER,
    },
    Storage::FileSystem::{CreateDirectoryW, FILE_ATTRIBUTE_REPARSE_POINT},
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

fn wide(value: impl AsRef<OsStr>) -> Vec<u16> {
    value.as_ref().encode_wide().chain([0]).collect()
}

struct Local(*mut c_void);
impl Drop for Local {
    fn drop(&mut self) {
        unsafe {
            LocalFree(self.0);
        }
    }
}

fn sid_text(sid: *mut c_void) -> io::Result<String> {
    let mut text = null_mut();
    // Windows returns a NUL-terminated allocation owned by the caller.
    if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let _allocation = Local(text.cast());
    let mut len = 0;
    unsafe {
        while *text.add(len) != 0 {
            len += 1;
        }
        Ok(String::from_utf16_lossy(std::slice::from_raw_parts(
            text, len,
        )))
    }
}

fn process_sid() -> io::Result<String> {
    let mut token = null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let mut required = 0;
    unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            null_mut(),
            0,
            &mut required,
        );
    }
    if required < size_of::<TOKEN_USER>() as u32 {
        return Err(io::Error::last_os_error());
    }
    let mut data = vec![0usize; (required as usize).div_ceil(size_of::<usize>())];
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            data.as_mut_ptr().cast(),
            required,
            &mut required,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    // The token buffer is word-aligned and outlives the borrowed SID.
    sid_text(unsafe { (*data.as_ptr().cast::<TOKEN_USER>()).User.Sid })
}

fn user() -> io::Result<&'static str> {
    static SID: OnceLock<String> = OnceLock::new();
    if let Some(sid) = SID.get() {
        return Ok(sid);
    }
    let sid = process_sid()?;
    Ok(SID.get_or_init(|| sid))
}

fn attributes<T>(
    directory: bool,
    create: impl FnOnce(*mut SECURITY_ATTRIBUTES) -> io::Result<T>,
) -> io::Result<T> {
    let sid = user()?;
    let inherit = if directory { "OICI" } else { "" };
    let sddl = wide(format!("O:{sid}D:P(A;{inherit};GA;;;{sid})"));
    let mut sd = null_mut();
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), 1, &mut sd, null_mut())
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let _allocation = Local(sd);
    let mut security = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd,
        bInheritHandle: 0,
    };
    create(&mut security)
}

pub(super) fn pipe(path: &str, first: bool) -> io::Result<NamedPipeServer> {
    attributes(false, |security| {
        // Tokio consumes the descriptor synchronously, and the OS copies its ACL.
        unsafe {
            ServerOptions::new()
                .reject_remote_clients(true)
                .first_pipe_instance(first)
                .create_with_security_attributes_raw(path, security.cast())
        }
    })
}

pub(super) fn private_directory(dir: &Path) -> io::Result<()> {
    let path = wide(dir);
    let created = attributes(true, |security| {
        if unsafe { CreateDirectoryW(path.as_ptr(), security) } != 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    });
    match created {
        Ok(()) => return Ok(()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let m = fs::symlink_metadata(dir)?;
    if !m.is_dir() || m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    private_acl(dir)
}

pub(super) fn protect_new_file(path: &Path) -> io::Result<()> {
    use windows_sys::Win32::Security::{SetFileSecurityW, PROTECTED_DACL_SECURITY_INFORMATION};
    let path = wide(path);
    attributes(false, |security| {
        if unsafe {
            SetFileSecurityW(
                path.as_ptr(),
                OWNER_SECURITY_INFORMATION
                    | DACL_SECURITY_INFORMATION
                    | PROTECTED_DACL_SECURITY_INFORMATION,
                (*security).lpSecurityDescriptor,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    })
}

pub(super) fn private_acl(path: &Path) -> io::Result<()> {
    let path = wide(path);
    let mut owner = null_mut();
    let mut acl = null_mut();
    let mut sd = null_mut();
    let error = unsafe {
        GetNamedSecurityInfoW(
            path.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            &mut acl,
            null_mut(),
            &mut sd,
        )
    };
    if error != 0 {
        return Err(io::Error::from_raw_os_error(error as i32));
    }
    let _allocation = Local(sd);
    if owner.is_null() || acl.is_null() || sid_text(owner)? != user()? {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    // Accept only ordinary allow entries for the owner, SYSTEM and local administrators.
    // Unexpected ACL shapes fail closed; we do not change an existing directory's ACL.
    for index in 0..unsafe { (*acl).AceCount } {
        let mut ace = null_mut();
        if unsafe { GetAce(acl, index.into(), &mut ace) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let kind = unsafe { (*ace.cast::<ACE_HEADER>()).AceType };
        if kind == 1 {
            continue;
        } // ACCESS_DENIED_ACE_TYPE
        if kind != 0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        } // ACCESS_ALLOWED_ACE_TYPE
        let trustee = sid_text(unsafe {
            addr_of!((*ace.cast::<ACCESS_ALLOWED_ACE>()).SidStart)
                .cast_mut()
                .cast()
        })?;
        if trustee != user()? && trustee != "S-1-5-18" && trustee != "S-1-5-32-544" {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    Ok(())
}
