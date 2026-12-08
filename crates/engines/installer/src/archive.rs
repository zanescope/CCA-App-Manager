//! Streaming, single-disk ZIP/ZIP64 extraction for portable installations.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use flate2::write::DeflateEncoder;
use flate2::{Compression, Decompress, FlushDecompress, Status};
use rawzip::{CompressionMethod, FileReader, ReaderAt, ZipArchive, ZipFileHeaderRecord};
use tx_engine::{create_synced_directories, publish_new, retry_transient_fs, sync_parent};

use crate::paths::reject_symlink_chain_within;
use crate::{InstallerError, Result};

const EOCD_SIG: u32 = 0x0605_4b50;
const CD_SIG: u32 = 0x0201_4b50;
const LFH_SIG: u32 = 0x0403_4b50;

pub const DEFAULT_MAX_EXTRACT_FILES: usize = 20_000;
// Modern Electron MSIX packages (~700 MiB compressed) can unpack past 2 GiB.
pub const DEFAULT_MAX_EXTRACT_BYTES: u64 = 4 * 1024 * 1024 * 1024; // 4 GiB

#[derive(Debug, Clone, Copy)]
pub struct ExtractLimits {
    pub max_files: usize,
    pub max_total_bytes: u64,
}

impl Default for ExtractLimits {
    fn default() -> Self {
        Self {
            max_files: DEFAULT_MAX_EXTRACT_FILES,
            max_total_bytes: DEFAULT_MAX_EXTRACT_BYTES,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedArchiveSummary {
    pub extracted_files: usize,
    pub total_bytes: u64,
}

fn invalid(message: impl std::fmt::Display) -> InstallerError {
    InstallerError::InvalidArchive(message.to_string())
}

// EOCD is followed only by its comment. Selecting a candidate by its declared
// end preserves comments which themselves contain a ZIP signature.
fn open_archive<R: ReaderAt>(
    reader: R,
    len: u64,
    scratch: &mut [u8],
) -> Result<(ZipArchive<R>, u64)> {
    const FIXED: usize = 22;
    let tail_len = len.min((FIXED + u16::MAX as usize) as u64) as usize;
    let tail_start = len - tail_len as u64;
    let tail = &mut scratch[..tail_len];
    reader.read_exact_at(tail, tail_start)?;
    let end = tail
        .windows(FIXED)
        .enumerate()
        .rev()
        .find_map(|(i, record)| {
            let comment_len = u16::from_le_bytes([record[20], record[21]]) as usize;
            (record.starts_with(&EOCD_SIG.to_le_bytes()) && i + FIXED + comment_len == tail_len)
                .then_some(i)
        })
        .ok_or_else(|| invalid("未找到有效 ZIP 结束目录记录"))?;
    let footer = &tail[end..end + FIXED];
    let offset = tail_start + end as u64;
    let mut locator = [0; 20];
    if offset >= 20 {
        reader.read_exact_at(&mut locator, offset - 20)?;
    }
    let u64_at = |bytes: &[u8], index: usize| {
        u64::from_le_bytes(bytes[index..index + 8].try_into().unwrap())
    };
    let (cd_size, bound) = if locator.starts_with(&0x0706_4b50u32.to_le_bytes()) {
        if locator[4..8] != [0; 4]
            || locator[16..20] != 1u32.to_le_bytes()
            || !footer[4..8]
                .as_chunks::<2>()
                .0
                .iter()
                .all(|field| *field == [0, 0] || *field == [255, 255])
        {
            return Err(invalid("不支持多卷 ZIP64"));
        }
        let pos = u64_at(&locator, 8);
        if pos.checked_add(56).is_none_or(|end| end > offset - 20) {
            return Err(invalid("ZIP64 结束目录越界"));
        }
        let mut record = [0; 56];
        reader.read_exact_at(&mut record, pos)?;
        if !record.starts_with(&0x0606_4b50u32.to_le_bytes())
            || record[16..24] != [0; 8]
            || record[24..32] != record[32..40]
            || pos
                .checked_add(12)
                .and_then(|n| n.checked_add(u64_at(&record, 4)))
                != Some(offset - 20)
        {
            return Err(invalid("ZIP64 结束目录无效或包含多个分卷"));
        }
        (u64_at(&record, 40), pos)
    } else {
        if footer[4..8] != [0; 4] || footer[8..10] != footer[10..12] {
            return Err(invalid("不支持多卷 ZIP"));
        }
        (
            u64::from(u32::from_le_bytes(footer[12..16].try_into().unwrap())),
            offset,
        )
    };
    let archive = rawzip::ZipLocator::new()
        .locate_in_reader(reader, scratch, offset + 4)
        .map_err(|(_, e)| invalid(e))?;
    if archive.end_offset() != len {
        return Err(invalid("ZIP 结束目录记录边界无效"));
    }
    let directory_end = archive
        .directory_offset()
        .checked_add(cd_size)
        .filter(|end| *end <= bound)
        .ok_or_else(|| invalid("ZIP 中央目录超出文件边界"))?;
    Ok((archive, directory_end))
}

fn sanitize_zip_relative_path(raw_name: &str) -> Result<PathBuf> {
    if raw_name.is_empty() || raw_name.contains('\0') {
        return Err(InstallerError::UnsafePath("ZIP 条目路径非法".into()));
    }
    if raw_name.starts_with('/') || raw_name.starts_with('\\') {
        return Err(InstallerError::UnsafePath(format!(
            "拒绝包含绝对路径的 ZIP 条目: {raw_name}"
        )));
    }
    let normalized = raw_name.replace('\\', "/");
    if normalized.len() >= 2 && normalized.as_bytes()[1] == b':' {
        return Err(InstallerError::UnsafePath(format!(
            "拒绝包含盘符前缀的 ZIP 条目: {raw_name}"
        )));
    }
    let mut clean = PathBuf::new();
    for seg in normalized.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return Err(InstallerError::UnsafePath(format!(
                "检测到 Zip Slip 上级目录越界条目: {raw_name}"
            )));
        }
        #[cfg(windows)]
        {
            let stem = seg
                .split('.')
                .next()
                .unwrap_or(seg)
                .trim_end_matches(' ')
                .to_ascii_uppercase();
            let numbered_device = stem
                .strip_prefix("COM")
                .or_else(|| stem.strip_prefix("LPT"))
                .is_some_and(|suffix| {
                    matches!(
                        suffix,
                        "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                    )
                });
            if seg.ends_with(['.', ' '])
                || seg.contains([':', '<', '>', '"', '|', '?', '*'])
                || seg.chars().any(char::is_control)
                || numbered_device
                || matches!(
                    stem.as_str(),
                    "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
                )
            {
                return Err(InstallerError::UnsafePath(format!(
                    "ZIP 条目含有非法 Windows 文件名: {seg}"
                )));
            }
        }
        let p = Path::new(seg);
        if p.components().any(|c| !matches!(c, Component::Normal(_))) {
            return Err(InstallerError::UnsafePath(format!(
                "拒绝非法路径段: {raw_name}"
            )));
        }
        clean.push(seg);
    }
    Ok(clean)
}

/// The byte entry point shares all checks with the seekable file entry point.
pub fn extract_zip_bytes_safely(
    data: &[u8],
    dest_dir: &Path,
    limits: ExtractLimits,
) -> Result<ExtractedArchiveSummary> {
    extract_zip(data, data.len() as u64, dest_dir, limits)
}

pub fn extract_zip_file_safely(
    zip_path: &Path,
    dest_dir: &Path,
    limits: ExtractLimits,
) -> Result<ExtractedArchiveSummary> {
    let file = File::open(zip_path)?;
    let length = file.metadata()?.len();
    if length > limits.max_total_bytes {
        return Err(invalid(format!(
            "压缩包体积（{length} 字节）超过允许上限（{} 字节）",
            limits.max_total_bytes
        )));
    }
    extract_zip(FileReader::from(file), length, dest_dir, limits)
}

fn extract_zip<R: ReaderAt>(
    reader: R,
    length: u64,
    dest: &Path,
    limits: ExtractLimits,
) -> Result<ExtractedArchiveSummary> {
    let mut directory_buffer = vec![0; rawzip::MAX_CENTRAL_DIRECTORY_RECORD_SIZE];
    let (archive, directory_end) = open_archive(reader, length, &mut directory_buffer)?;
    if archive.entries_hint() > limits.max_files as u64 {
        return Err(invalid("ZIP 条目数超过安全上限"));
    }
    reject_symlink_chain_within(dest, dest)?;
    create_synced_directories(dest)?;
    let mut entries = archive.entries(&mut directory_buffer);
    let mut local_buffer = vec![0; 2 * u16::MAX as usize];
    let mut count = 0u64;
    let mut summary = ExtractedArchiveSummary {
        extracted_files: 0,
        total_bytes: 0,
    };
    while entries.next_offset() < directory_end {
        let Some(header) = entries.next_entry().map_err(invalid)? else {
            break;
        };
        let record_size = 46
            + header.file_path().as_bytes().len()
            + header.extra_fields().remaining_bytes().len()
            + header.comment().as_bytes().len();
        if record_size as u64 > directory_end - header.central_directory_offset() {
            return Err(invalid("ZIP 中央目录条目超出声明的边界"));
        }
        count += 1;
        if count > limits.max_files as u64 || count > archive.entries_hint() {
            return Err(invalid("ZIP 条目计数无效或超过安全上限"));
        }
        let name = std::str::from_utf8(header.file_path().as_bytes())
            .map_err(|_| invalid("ZIP 文件名不是有效 UTF-8"))?;
        let rel = sanitize_zip_relative_path(name)?;
        if header.mode().is_symlink() {
            return Err(InstallerError::UnsafePath(format!(
                "拒绝解压符号链接: {name}"
            )));
        }
        let dir = name.ends_with(['/', '\\']);
        if header.uncompressed_size_hint() > limits.max_total_bytes - summary.total_bytes
            || (dir && header.uncompressed_size_hint() != 0)
        {
            return Err(invalid("ZIP 条目长度超过允许上限"));
        }
        let entry = archive.get_entry(header.wayfinder()).map_err(invalid)?;
        if entry.compressed_data_range().1 > archive.directory_offset() {
            return Err(invalid("ZIP 条目数据超出边界"));
        }
        let local = entry.local_header(&mut local_buffer).map_err(invalid)?;
        if header.flags().is_encrypted()
            || header.flags().is_masked()
            || header.flags().has_strong_encryption()
            || local.flags() != header.flags()
            || local.compression_method() != header.compression_method()
            || local.file_path().as_bytes() != header.file_path().as_bytes()
        {
            return Err(invalid("ZIP 条目头不一致或条目已加密"));
        }

        if header.flags().has_data_descriptor() {
            verify_descriptor(&archive, entry.compressed_data_range().1, &header)?;
        }
        let input = entry.reader();
        let path = dest.join(&rel);
        reject_symlink_chain_within(dest, &path)?;
        if dir || rel.as_os_str().is_empty() {
            if header.uncompressed_size_hint() != 0 {
                return Err(invalid("ZIP 目录不可含文件正文"));
            }
            stream_entry(input, &header, io::sink())?;
            create_synced_directories(&path)?;
        } else {
            let parent = path.parent().ok_or_else(|| invalid("ZIP 文件缺少父目录"))?;
            create_synced_directories(parent)?;
            let (mut file, temp) = PendingEntry::create(parent, &path)?;
            stream_entry(input, &header, &mut file)?;
            #[cfg(unix)]
            if header.version_made_by().creator_system() == rawzip::CreatorSystem::UNIX
                && header.mode().permissions() != 0
            {
                use std::os::unix::fs::PermissionsExt;
                file.set_permissions(fs::Permissions::from_mode(header.mode().permissions()))?;
            }
            file.sync_all()?;
            drop(file);
            publish_new(&temp.0, &path)?;
            summary.extracted_files += 1;
            summary.total_bytes += header.uncompressed_size_hint();
        }
    }
    if count != archive.entries_hint() || entries.next_offset() > directory_end {
        return Err(invalid("ZIP 条目数与结束目录不一致"));
    }
    Ok(summary)
}

// Some streaming writers reserve ZIP64 sizes locally and later use ordinary
// sizes in the central directory. Compare against both descriptor widths rather
// than inferring the on-disk width solely from the central header.
fn verify_descriptor<R: ReaderAt>(
    archive: &ZipArchive<R>,
    offset: u64,
    header: &ZipFileHeaderRecord<'_>,
) -> Result<()> {
    let mut record = [0; 24];
    let len = (archive.directory_offset() - offset).min(record.len() as u64) as usize;
    archive
        .get_ref()
        .read_exact_at(&mut record[..len], offset)?;
    let data = &record[..len];
    let crc = header.crc32().to_le_bytes();
    let compressed = header.compressed_size_hint();
    let uncompressed = header.uncompressed_size_hint();
    let matches = |record: &[u8]| {
        let Some(sizes) = record.strip_prefix(crc.as_slice()) else {
            return false;
        };
        let wide = sizes.starts_with(&compressed.to_le_bytes())
            && sizes.get(8..16) == Some(&uncompressed.to_le_bytes());
        let narrow = match (u32::try_from(compressed), u32::try_from(uncompressed)) {
            (Ok(c), Ok(u)) => {
                sizes.starts_with(&c.to_le_bytes()) && sizes.get(4..8) == Some(&u.to_le_bytes())
            }
            _ => false,
        };
        wide || narrow
    };
    if matches(data)
        || data
            .strip_prefix(&[0x50, 0x4b, 0x07, 0x08])
            .is_some_and(matches)
    {
        return Ok(());
    }
    Err(invalid(
        "ZIP Data Descriptor 与中央目录的 CRC-32 或长度不一致",
    ))
}

// Keep unverified output private. publish_new never overwrites an existing file,
// and the guard removes only this operation's newly-created sibling.
struct PendingEntry(PathBuf);

impl PendingEntry {
    fn create(parent: &Path, target: &Path) -> Result<(File, Self)> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = parent.join(format!(".cca-zip-{}-{id}.tmp", std::process::id()));
            if path
                .file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case(target.file_name().unwrap_or_default()))
            {
                continue;
            }
            match retry_transient_fs(|| options.open(&path)) {
                Ok(file) => return Ok((file, Self(path))),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.into()),
            }
        }
    }
}

impl Drop for PendingEntry {
    fn drop(&mut self) {
        if retry_transient_fs(|| fs::remove_file(&self.0)).is_ok() {
            let _ = sync_parent(&self.0);
        }
    }
}

// Account for actual inflation before every write. A bounded declared size
// alone cannot constrain a decoder producing more data than the header claims.
fn stream_entry(
    input: impl Read,
    header: &ZipFileHeaderRecord<'_>,
    mut output: impl Write,
) -> Result<()> {
    const CHUNK: usize = 32 * 1024;
    let mut input = BufReader::with_capacity(CHUNK, input);
    let mut crc = crc32fast::Hasher::new();
    let mut total = 0u64;
    let mut write = |chunk: &[u8]| -> Result<()> {
        if chunk.len() as u64 > header.uncompressed_size_hint() - total {
            return Err(invalid("ZIP 条目实际解压长度超过声明或安全上限"));
        }
        total += chunk.len() as u64;
        crc.update(chunk);
        output.write_all(chunk)?;
        Ok(())
    };
    match header.compression_method() {
        CompressionMethod::STORE => {
            if header.compressed_size_hint() != header.uncompressed_size_hint() {
                return Err(invalid("STORED 条目长度不一致"));
            }
            loop {
                let chunk = input.fill_buf()?;
                if chunk.is_empty() {
                    break;
                }
                write(chunk)?;
                let len = chunk.len();
                input.consume(len);
            }
        }
        CompressionMethod::DEFLATE => {
            let mut decoder = Decompress::new(false);
            let mut buffer = [0u8; CHUNK];
            loop {
                let compressed = input.fill_buf()?;
                let (was_in, was_out) = (decoder.total_in(), decoder.total_out());
                let status = decoder
                    .decompress(compressed, &mut buffer, FlushDecompress::None)
                    .map_err(invalid)?;
                let consumed = (decoder.total_in() - was_in) as usize;
                let produced = (decoder.total_out() - was_out) as usize;
                input.consume(consumed);
                write(&buffer[..produced])?;
                if status == Status::StreamEnd {
                    break;
                }
                if consumed == 0 && produced == 0 {
                    return Err(invalid("DEFLATE 条目数据截断"));
                }
            }
            if decoder.total_in() != header.compressed_size_hint() {
                return Err(invalid("DEFLATE 条目压缩长度不一致"));
            }
        }
        method => {
            return Err(invalid(format!(
                "不支持的 ZIP 压缩方式 {}",
                method.as_u16()
            )))
        }
    }
    if total != header.uncompressed_size_hint() || crc.finalize() != header.crc32() {
        return Err(invalid("ZIP 条目 CRC-32 或解压长度校验失败"));
    }
    Ok(())
}

/// Deterministic pure-Rust ZIP builder (DEFLATE compressed) used by tests and local packaging.
pub fn build_zip_from_files(files: &BTreeMap<String, Vec<u8>>) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut central_dir = Vec::new();

    for (name, raw) in files {
        let name_bytes = name.as_bytes();
        let crc = crc32fast::hash(raw);
        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(raw)?;
        let compressed = encoder.finish()?;

        let lfh_offset = out.len() as u32;
        // Local File Header
        out.extend_from_slice(&LFH_SIG.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0u16.to_le_bytes()); // flags
        out.extend_from_slice(&8u16.to_le_bytes()); // DEFLATE
        out.extend_from_slice(&0u16.to_le_bytes()); // mod time
        out.extend_from_slice(&0u16.to_le_bytes()); // mod date
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
        out.extend_from_slice(&(raw.len() as u32).to_le_bytes());
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(&compressed);

        // Central Directory Entry
        central_dir.extend_from_slice(&CD_SIG.to_le_bytes());
        central_dir.extend_from_slice(&((3u16 << 8) | 20u16).to_le_bytes()); // Unix + 2.0
        central_dir.extend_from_slice(&20u16.to_le_bytes());
        central_dir.extend_from_slice(&0u16.to_le_bytes());
        central_dir.extend_from_slice(&8u16.to_le_bytes());
        central_dir.extend_from_slice(&0u16.to_le_bytes());
        central_dir.extend_from_slice(&0u16.to_le_bytes());
        central_dir.extend_from_slice(&crc.to_le_bytes());
        central_dir.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
        central_dir.extend_from_slice(&(raw.len() as u32).to_le_bytes());
        central_dir.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        central_dir.extend_from_slice(&0u16.to_le_bytes());
        central_dir.extend_from_slice(&0u16.to_le_bytes());
        central_dir.extend_from_slice(&0u16.to_le_bytes());
        central_dir.extend_from_slice(&0u16.to_le_bytes());
        central_dir.extend_from_slice(&(0o100644u32 << 16).to_le_bytes());
        central_dir.extend_from_slice(&lfh_offset.to_le_bytes());
        central_dir.extend_from_slice(name_bytes);
    }

    let cd_offset = out.len() as u32;
    let cd_size = central_dir.len() as u32;
    out.extend_from_slice(&central_dir);

    // End of Central Directory
    out.extend_from_slice(&EOCD_SIG.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    // A logical 4 GiB prefix exercises full-width central and local offsets
    // without allocating disk space or relying on platform sparse-file policy.
    struct SparseZip {
        prefix: u64,
        tail: Vec<u8>,
        read: Cell<usize>,
    }

    impl ReaderAt for SparseZip {
        fn read_at(&self, dst: &mut [u8], pos: u64) -> io::Result<usize> {
            let end = self.prefix + self.tail.len() as u64;
            let n = end.saturating_sub(pos).min(dst.len() as u64) as usize;
            let zeros = self.prefix.saturating_sub(pos).min(n as u64) as usize;
            dst[..zeros].fill(0);
            if n != zeros {
                let start = pos.saturating_sub(self.prefix) as usize;
                dst[zeros..n].copy_from_slice(&self.tail[start..start + n - zeros]);
            }
            self.read.set(self.read.get() + n);
            Ok(n)
        }
    }

    #[test]
    fn zip64_offsets_above_four_gib_are_read_with_bounded_io() {
        let prefix = u64::from(u32::MAX) + 8192;
        let mut archive = rawzip::ZipArchiveWriter::builder()
            .with_offset(prefix)
            .build(Vec::new());
        let (mut data, config) = archive.new_file("readme").start().unwrap();
        let mut entry = config.wrap(&mut data);
        entry.write_all(b"streamed").unwrap();
        let (_, desc) = entry.finish().unwrap();
        data.finish(desc).unwrap();
        let zip = SparseZip {
            prefix,
            tail: archive.finish().unwrap(),
            read: Cell::new(0),
        };
        let length = prefix + zip.tail.len() as u64;
        let dest = std::env::temp_dir().join(format!("cca-sparse-zip-{}", std::process::id()));
        let result = extract_zip(&zip, length, &dest, ExtractLimits::default()).unwrap();
        assert_eq!((result.extracted_files, result.total_bytes), (1, 8));
        assert!(zip.read.get() < 256 * 1024, "{} bytes read", zip.read.get());
        assert_eq!(fs::read(dest.join("readme")).unwrap(), b"streamed");
        fs::remove_dir_all(dest).unwrap();
    }
}
