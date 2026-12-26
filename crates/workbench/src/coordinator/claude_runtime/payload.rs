use super::{invalid, manifest::Pin, WorkbenchError};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, Read, Seek},
    path::{Component, Path, PathBuf},
};
use tx_engine::{checked_path, create_synced_directories, file_sha256_hex, write_synced_bytes};

const MAX_UNPACKED: u64 = 1024 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
struct Payload {
    sha256: String,
    size: u64,
}

pub(super) fn architecture(path: &Path) -> Result<&'static str, WorkbenchError> {
    use binary_inspect::{Image, PeAbi};
    let mut file = File::open(path)?;
    let image = binary_inspect::runtime_image(&mut file).map_err(|e| {
        if e.kind() == io::ErrorKind::InvalidData {
            invalid()
        } else {
            e.into()
        }
    })?;
    Ok(match image {
        Image::Windows(PeAbi::X64) => "win32-x64",
        Image::Windows(PeAbi::Arm64 | PeAbi::Arm64Ec | PeAbi::Arm64X) => "win32-arm64",
        Image::LinuxX64 => "linux-x64",
        Image::LinuxArm64 => "linux-arm64",
        Image::MacX64 => "darwin-x64",
        Image::MacArm64 => "darwin-arm64",
        Image::MacUniversal if cfg!(target_arch = "aarch64") => "darwin-arm64",
        Image::MacUniversal => "darwin-x64",
    })
}

pub(super) fn destination(home: &Path, pin: &Pin) -> Result<PathBuf, WorkbenchError> {
    let home = checked_path(home)?;
    let root = checked_path(&home.join("claude-code"))?;
    let version = checked_path(&root.join(&pin.version))?;
    Ok(checked_path(&version.join(&pin.checksum[..12]))?)
}

pub(super) fn ready(dir: &Path, pin: &Pin) -> Result<bool, WorkbenchError> {
    let marker = checked_path(&dir.join(".verified"))?;
    let mut binary = dir.to_owned();
    for part in Path::new(pin.executable()).components() {
        binary = checked_path(&binary.join(part))?
    }
    let meta = checked_path(&dir.join(".payload"))?;
    if !marker.is_file()
        || marker.metadata()?.len() > 128
        || fs::read(&marker)? != pin.checksum.as_bytes()
        || !binary.is_file()
        || !(20..=MAX_UNPACKED).contains(&binary.metadata()?.len())
        || architecture(&binary).ok() != Some(pin.platform.as_str())
    {
        return Ok(false);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if binary.metadata()?.permissions().mode() & 0o100 == 0 {
            return Ok(false);
        }
    }
    // Native macOS installs do not write a standalone .payload receipt.
    if pin.archive == "claude.app.tar.zst"
        && !checked_path(&dir.join("claude.app/Contents/Info.plist"))?.is_file()
    {
        return Ok(false);
    }
    if !meta.is_file() {
        return Ok(pin.archive == "claude.app.tar.zst");
    }
    if meta.metadata()?.len() > 1024 {
        return Ok(false);
    }
    let Ok(receipt) = serde_json::from_slice::<Payload>(&fs::read(meta)?) else {
        return Ok(false);
    };
    Ok(receipt.size == binary.metadata()?.len() && file_sha256_hex(&binary)? == receipt.sha256)
}

fn unpack_bundle(reader: impl Read, root: &Path) -> Result<(), WorkbenchError> {
    let mut archive = tar::Archive::new(reader);
    let mut remaining = MAX_UNPACKED;
    for (i, entry) in archive.entries()?.enumerate() {
        let mut entry = entry?;
        let name = entry.path()?.into_owned();
        if i >= 4096
            || !name.starts_with("claude.app")
            || !name.components().all(|c| matches!(c, Component::Normal(_)))
            || name.to_string_lossy().contains(['\\', ':'])
        {
            return Err(invalid());
        }
        let out = root.join(&name);
        let ty = entry.header().entry_type();
        if ty.is_dir() {
            fs::create_dir_all(out)?;
            continue;
        }
        if !ty.is_file() {
            return Err(invalid());
        }
        remaining = remaining.checked_sub(entry.size()).ok_or_else(invalid)?;
        fs::create_dir_all(out.parent().ok_or_else(invalid)?)?;
        let mut file = File::create_new(out)?;
        if io::copy(&mut entry, &mut file)? != entry.size() {
            return Err(invalid());
        }
        file.sync_all()?;
    }
    Ok(())
}

// Snapshot the exact compressed bytes under our control before decoding, including for
// removable media and writable Downloads folders. No executable is ever started here.
pub(super) fn snapshot(path: &Path, pin: &Pin) -> Result<File, WorkbenchError> {
    let path = checked_path(path)?;
    if !path.is_file() || path.metadata()?.len() != pin.size {
        return Err(invalid());
    }
    let mut tmp = tempfile::NamedTempFile::new()?;
    if io::copy(&mut File::open(path)?.take(pin.size + 1), &mut tmp)? != pin.size
        || file_sha256_hex(tmp.path())? != pin.checksum
    {
        return Err(invalid());
    }
    tmp.rewind()?;
    Ok(tmp.into_file())
}

pub(super) fn install(archive: &mut File, dir: &Path, pin: &Pin) -> Result<(), WorkbenchError> {
    let parent = dir.parent().ok_or_else(invalid)?;
    create_synced_directories(parent)?;
    let stage = tempfile::tempdir_in(parent)?;
    let binary = stage.path().join(pin.executable());
    archive.rewind()?;
    let mut decoder = zstd::stream::read::Decoder::new(archive)?;
    decoder.window_log_max(27)?;
    let mut bounded = decoder.take(MAX_UNPACKED + 1);
    if pin.archive == "claude.app.tar.zst" {
        unpack_bundle(&mut bounded, stage.path())?;
        io::copy(&mut bounded, &mut io::sink())?;
    } else {
        let mut file = File::create_new(&binary)?;
        io::copy(&mut bounded, &mut file)?;
        file.sync_all()?;
    }
    if bounded.limit() == 0 || architecture(&binary)? != pin.platform {
        return Err(invalid());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o755))?;
    }
    let receipt = Payload {
        sha256: file_sha256_hex(&binary)?,
        size: binary.metadata()?.len(),
    };
    write_synced_bytes(
        &stage.path().join(".payload"),
        &serde_json::to_vec(&receipt)?,
    )?;
    write_synced_bytes(&stage.path().join(".verified"), pin.checksum.as_bytes())?;
    if !ready(stage.path(), pin)? {
        return Err(invalid());
    }
    // Never merge a partial extraction into an existing runtime or remove unknown data.
    // Keep the previous generation until publication and final verification succeed.
    let previous = stage.path().with_extension("previous");
    checked_path(dir)?;
    let replace = dir.try_exists()?;
    if replace {
        if ready(dir, pin)? {
            return Ok(());
        }
        let marker = checked_path(&dir.join(".verified"))?;
        if !marker.is_file()
            || marker.metadata()?.len() != 64
            || fs::read(marker)? != pin.checksum.as_bytes()
        {
            return Err(WorkbenchError::precondition(
                "该版本运行目录已有其他文件。请退出 Claude 并核对目录后重试。",
            ));
        }
        tx_engine::ensure_tree_has_no_links(dir)?;
        if previous.try_exists()? {
            return Err(invalid());
        }
        fs::rename(dir, &previous)?;
    }
    if let Err(err) = fs::rename(stage.path(), dir) {
        if replace {
            fs::rename(&previous, dir)?;
        }
        return Err(err.into());
    }
    if replace {
        if !ready(dir, pin)? {
            fs::rename(dir, stage.path())?;
            fs::rename(&previous, dir)?;
            return Err(invalid());
        }
        tx_engine::remove_tree_no_links(&previous)?;
    }
    Ok(())
}
