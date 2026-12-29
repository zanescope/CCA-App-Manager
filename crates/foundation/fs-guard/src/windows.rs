use super::{has_reparse_or_symlink_attr, non_redirecting_tag};
use std::{
    fs::File,
    io,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
};
use windows_sys::Win32::Storage::FileSystem::{
    FileAttributeTagInfo, FileIdInfo, GetFileInformationByHandleEx, FILE_ATTRIBUTE_TAG_INFO,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO,
};

pub(super) fn inspect(path: &Path) -> io::Result<File> {
    File::options()
        .access_mode(0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
}

pub(super) fn tag(file: &File) -> io::Result<u32> {
    let mut info = FILE_ATTRIBUTE_TAG_INFO::default();
    // SAFETY: This live handle and the correctly sized, typed buffer outlive the call.
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileAttributeTagInfo,
            (&mut info as *mut FILE_ATTRIBUTE_TAG_INFO).cast(),
            std::mem::size_of_val(&info) as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(info.ReparseTag)
}

/// The caller must have opened this handle with FILE_FLAG_OPEN_REPARSE_POINT.
pub fn handle_is_redirect(file: &File) -> io::Result<bool> {
    Ok(has_reparse_or_symlink_attr(&file.metadata()?) && !non_redirecting_tag(tag(file)?))
}

fn identity(file: &File) -> io::Result<(u64, [u8; 16])> {
    let mut id = FILE_ID_INFO::default();
    // SAFETY: FileIdInfo writes precisely one FILE_ID_INFO to the live buffer.
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            (&mut id as *mut FILE_ID_INFO).cast(),
            std::mem::size_of_val(&id) as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if id.FileId.Identifier == [0; 16] {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok((id.VolumeSerialNumber, id.FileId.Identifier))
}

/// Compare both names across a failed ReplaceFileW. Never keep a file
/// open during the swap or require permission to read file contents.
pub fn replacement_stamp(path: &Path) -> io::Result<impl PartialEq> {
    use std::os::windows::fs::MetadataExt;

    let file = inspect(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || handle_is_redirect(&file)? {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok((
        identity(&file)?,
        metadata.file_size(),
        metadata.last_write_time(),
    ))
}

/// Hold the no-follow handle until the normal read handle has been matched.
/// The first handle requests no data access, preserving the caller's sharing policy.
pub fn open_read_shared(path: &Path, share: u32) -> io::Result<File> {
    let inspected = inspect(path)?;
    if !inspected.metadata()?.is_file() || handle_is_redirect(&inspected)? {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    read_checked(path, share, &inspected)
}

fn read_checked(path: &Path, share: u32, inspected: &File) -> io::Result<File> {
    let file = File::options().read(true).share_mode(share).open(path)?;
    if identity(inspected)? != identity(&file)? {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(file)
}

#[test]
fn data_handle_must_still_name_the_inspected_file() {
    use std::fs;
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_DELETE;
    let root = std::env::temp_dir().join(format!("cca-reparse-{}", std::process::id()));
    let path = root.join("candidate");
    fs::create_dir(&root).unwrap();
    fs::write(&path, b"original").unwrap();
    let original = inspect(&path).unwrap();
    drop(read_checked(&path, FILE_SHARE_DELETE, &original).unwrap());
    fs::rename(&path, root.join("retired")).unwrap();
    fs::write(&path, b"replaced").unwrap();
    let result = read_checked(&path, FILE_SHARE_DELETE, &original);
    drop(original);
    fs::remove_dir_all(root).unwrap();
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
}
