use std::io;
#[cfg(unix)]
use {
    super::locator::private_directory,
    std::path::{Path, PathBuf},
};

#[cfg(unix)]
pub(super) struct Listener {
    listener: tokio::net::UnixListener,
    path: PathBuf,
}
#[cfg(unix)]
impl Listener {
    pub(super) fn bind(tag: &str) -> io::Result<Self> {
        use std::os::unix::fs::PermissionsExt;
        let dir =
            Path::new("/tmp").join(format!("cca-acct-{}", rustix::process::geteuid().as_raw()));
        private_directory(&dir)?;
        let path = dir.join(format!("{tag}.sock"));
        let listener = tokio::net::UnixListener::bind(&path)?;
        let bound = Self { listener, path };
        std::fs::set_permissions(&bound.path, std::fs::Permissions::from_mode(0o600))?;
        Ok(bound)
    }
    pub(super) async fn accept(&mut self) -> io::Result<tokio::net::UnixStream> {
        self.listener.accept().await.map(|(stream, _)| stream)
    }
}
#[cfg(unix)]
impl Drop for Listener {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(windows)]
pub(super) struct Listener {
    pipe: tokio::net::windows::named_pipe::NamedPipeServer,
    path: String,
}
#[cfg(windows)]
impl Listener {
    pub(super) fn bind(tag: &str) -> io::Result<Self> {
        let path = format!(r"\\.\pipe\cca-acct-{tag}");
        let pipe = super::windows::pipe(&path, true)?;
        Ok(Self { pipe, path })
    }
    pub(super) async fn accept(
        &mut self,
    ) -> io::Result<tokio::net::windows::named_pipe::NamedPipeServer> {
        loop {
            let connected = self.pipe.connect().await;
            // A client can leave before ConnectNamedPipe completes. Retire that instance
            // while keeping the name continuously bound for the next legitimate caller.
            let next = super::windows::pipe(&self.path, false)?;
            let stream = std::mem::replace(&mut self.pipe, next);
            match connected {
                Ok(()) => return Ok(stream),
                Err(e) if matches!(e.raw_os_error(), Some(109 | 232 | 233)) => continue,
                Err(e) => return Err(e),
            }
        }
    }
}
