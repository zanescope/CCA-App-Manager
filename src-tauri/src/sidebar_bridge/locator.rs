use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

fn denied() -> io::Error {
    io::Error::from(io::ErrorKind::PermissionDenied)
}

#[cfg(unix)]
pub(super) fn private_directory(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    match fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let m = fs::symlink_metadata(dir)?;
    if !m.is_dir() || m.uid() != rustix::process::geteuid().as_raw() || m.mode() & 0o777 != 0o700 {
        return Err(denied());
    }
    Ok(())
}
#[cfg(windows)]
pub(super) use super::windows::private_directory;

fn require_regular(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) => {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if m.file_attributes()
                    & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
                    != 0
                {
                    return Err(denied());
                }
                super::windows::private_acl(path)?;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if m.uid() != rustix::process::geteuid().as_raw() || m.mode() & 0o777 != 0o600 {
                    return Err(denied());
                }
            }
            if !m.is_file() {
                return Err(denied());
            }
            Ok(())
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

pub(super) struct Registration {
    file: PathBuf,
    lock: File,
    expected: Zeroizing<String>,
}

impl Registration {
    pub(super) fn publish(home: &Path, id: &str, instance: &str) -> io::Result<Self> {
        let parent = home.join(".cca-app-manager");
        private_directory(&parent)?;
        let dir = parent.join("portal-bridge");
        private_directory(&dir)?;
        let file = dir.join(format!("{id}.json"));
        let lock_path = dir.join(format!("{id}.lock"));
        require_regular(&lock_path)?;
        let mut create_opts = OpenOptions::new();
        create_opts.read(true).write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            create_opts.mode(0o600);
        }
        let lock = match create_opts.open(&lock_path) {
            Ok(file) => {
                #[cfg(windows)]
                super::windows::protect_new_file(&lock_path)?;
                file
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                require_regular(&lock_path)?;
                let mut open_opts = OpenOptions::new();
                open_opts.read(true).write(true);
                open_opts.open(&lock_path)?
            }
            Err(e) => return Err(e),
        };
        lock.try_lock().map_err(io::Error::from)?;
        require_regular(&file)?;
        let expected = Zeroizing::new(format!(r#"{{"version":1,"instance":"{instance}"}}"#));
        let mut temp = tempfile::NamedTempFile::new_in(&dir)?;
        #[cfg(windows)]
        super::windows::protect_new_file(temp.path())?;
        temp.write_all(expected.as_bytes())?;
        temp.persist(&file).map_err(|e| e.error)?;
        lock.unlock()?;
        Ok(Self {
            file,
            lock,
            expected,
        })
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        // A newer same-flavor manager can replace the locator. Coordinate compare-and-remove
        // with publication so closing the older one cannot unlink the newer endpoint.
        if self.lock.try_lock().is_ok() {
            if require_regular(&self.file).is_ok()
                && fs::symlink_metadata(&self.file)
                    .is_ok_and(|m| m.len() == self.expected.len() as u64)
                && fs::read(&self.file).is_ok_and(|bytes| bytes == self.expected.as_bytes())
            {
                let _ = fs::remove_file(&self.file);
            }
            let _ = self.lock.unlock();
        }
    }
}
