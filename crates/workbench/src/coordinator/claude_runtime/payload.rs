use super::{invalid, manifest::Pin, WorkbenchError};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom},
    path::{Component, Path, PathBuf},
};
use tx_engine::{checked_path, create_synced_directories, file_sha256_hex, write_synced_bytes};

const MAX_UNPACKED: u64 = 1024 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
struct Payload {
    sha256: String,
    size: u64,
}

fn pe_arch(file: &mut File) -> Result<&'static str, WorkbenchError> {
    file.seek(SeekFrom::Start(60))?;
    let mut offset = [0; 4];
    file.read_exact(&mut offset)?;
    file.seek(SeekFrom::Start(u32::from_le_bytes(offset).into()))?;
    let mut header = [0; 6];
    file.read_exact(&mut header)?;
    match &header {
        b"PE\0\0\x64\x86" => Ok("win32-x64"),
        b"PE\0\0\x64\xaa" => Ok("win32-arm64"),
        _ => Err(invalid()),
    }
}

pub(super) fn architecture(path: &Path) -> Result<&'static str, WorkbenchError> {
    let mut file = File::open(path)?;
    let mut magic = [0; 20];
    file.read_exact(&mut magic)?;
    match &magic[..8] {
        b"\xcf\xfa\xed\xfe\x0c\0\0\x01" => Ok("darwin-arm64"),
        b"\xcf\xfa\xed\xfe\x07\0\0\x01" => Ok("darwin-x64"),
        m if m.starts_with(b"MZ") => pe_arch(&mut file),
        m if m.starts_with(b"\x7fELF\x02\x01") => match &magic[18..20] {
            b"\x3e\0" => Ok("linux-x64"),
            b"\xb7\0" => Ok("linux-arm64"),
            _ => Err(invalid()),
        },
        b if matches!(
            &b[..4],
            b"\xca\xfe\xba\xbe" | b"\xca\xfe\xba\xbf" | b"\xbe\xba\xfe\xca" | b"\xbf\xba\xfe\xca"
        ) =>
        {
            fat_arch(&mut file, &magic)
        }
        _ => Err(invalid()),
    }
}

fn fat_arch(file: &mut File, header: &[u8; 20]) -> Result<&'static str, WorkbenchError> {
    let little = header[0] != 0xca;
    let wide = header[if little { 0 } else { 3 }] == 0xbf;
    let word = |mut b: [u8; 4]| {
        if little {
            b.reverse()
        }
        u32::from_be_bytes(b)
    };
    let address = |b: &[u8]| -> u64 {
        if wide {
            let mut value = [0; 8];
            value.copy_from_slice(&b[..8]);
            if little {
                value.reverse()
            }
            u64::from_be_bytes(value)
        } else {
            u64::from(word([b[0], b[1], b[2], b[3]]))
        }
    };
    let count = word([header[4], header[5], header[6], header[7]]);
    if !(1..=32).contains(&count) {
        return Err(invalid());
    }
    let stride = if wide { 32 } else { 20 };
    let len = file.metadata()?.len();
    let mut ranges = Vec::new();
    let mut x64 = false;
    let mut arm64 = false;
    for i in 0..count {
        let mut item = [0; 32];
        file.seek(SeekFrom::Start(8 + u64::from(i) * stride))?;
        file.read_exact(&mut item[..stride as usize])?;
        let cpu = word([item[0], item[1], item[2], item[3]]);
        let offset = address(&item[8..]);
        let size = address(&item[if wide { 16 } else { 12 }..]);
        let end = offset.checked_add(size).ok_or_else(invalid)?;
        if offset < 8 + u64::from(count) * stride
            || size < 32
            || end > len
            || ranges
                .iter()
                .any(|&(start, stop)| offset < stop && start < end)
        {
            return Err(invalid());
        }
        ranges.push((offset, end));
        let mut slice = [0; 8];
        file.seek(SeekFrom::Start(offset))?;
        file.read_exact(&mut slice)?;
        if &slice[..4] != b"\xcf\xfa\xed\xfe" || slice[4..] != cpu.to_le_bytes() {
            return Err(invalid());
        }
        match cpu {
            0x0100_0007 => x64 = true,
            0x0100_000c => arm64 = true,
            _ => return Err(invalid()),
        }
    }
    match (x64, arm64) {
        (_, true) if !x64 || cfg!(target_arch = "aarch64") => Ok("darwin-arm64"),
        (true, _) => Ok("darwin-x64"),
        _ => Err(invalid()),
    }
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
