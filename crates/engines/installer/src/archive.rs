//! Pure-Rust, zero-unsafe hardened ZIP extractor and test archive builder.
//!
//! Security properties:
//! - Rejects Zip Slip traversal (`..`, absolute paths, Windows drive prefixes, NUL bytes)
//! - Rejects Unix symlinks (`S_IFLNK = 0o120000`) stored inside ZIP Central Directory
//! - Enforces entry count and total decompressed byte ceilings (anti-zip-bomb)
//! - Verifies CRC-32 of every extracted regular file (supports STORED=0 and DEFLATE=8)
//! - Persists extracted files via `tx_engine::write_synced_bytes`
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flate2::Compression;
use tx_engine::{create_synced_directories, write_synced_bytes};

use crate::{InstallerError, Result};

const EOCD_SIG: u32 = 0x0605_4b50;
const CD_SIG: u32 = 0x0201_4b50;
const LFH_SIG: u32 = 0x0403_4b50;

pub const DEFAULT_MAX_EXTRACT_FILES: usize = 20_000;
pub const DEFAULT_MAX_EXTRACT_BYTES: u64 = 2 * 1024 * 1024 * 1024; // 2 GiB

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

fn read_u16_le(data: &[u8], off: usize) -> Result<u16> {
    let slice = data
        .get(off..off + 2)
        .ok_or_else(|| InstallerError::InvalidArchive("ZIP 头部意外截断".into()))?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32_le(data: &[u8], off: usize) -> Result<u32> {
    let slice = data
        .get(off..off + 4)
        .ok_or_else(|| InstallerError::InvalidArchive("ZIP 头部意外截断".into()))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn find_eocd(data: &[u8]) -> Result<usize> {
    if data.len() < 22 {
        return Err(InstallerError::InvalidArchive(
            "文件长度不足，不是有效 ZIP".into(),
        ));
    }
    let min_pos = data.len().saturating_sub(22 + 65_535);
    for pos in (min_pos..=data.len() - 22).rev() {
        if read_u32_le(data, pos)? == EOCD_SIG {
            let comment_len = read_u16_le(data, pos + 20)? as usize;
            if pos + 22 + comment_len == data.len() {
                return Ok(pos);
            }
        }
    }
    Err(InstallerError::InvalidArchive(
        "未找到 ZIP 结束目录记录（EOCD）".into(),
    ))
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

/// Safely extract a ZIP archive into `dest_dir`, validating Zip Slip, symlinks,
/// size ceilings, and CRC-32 checksums.
pub fn extract_zip_bytes_safely(
    data: &[u8],
    dest_dir: &Path,
    limits: ExtractLimits,
) -> Result<ExtractedArchiveSummary> {
    let eocd_pos = find_eocd(data)?;
    let entry_count = read_u16_le(data, eocd_pos + 10)? as usize;
    let cd_size = read_u32_le(data, eocd_pos + 12)? as usize;
    let cd_offset = read_u32_le(data, eocd_pos + 16)? as usize;

    if entry_count > limits.max_files {
        return Err(InstallerError::InvalidArchive(format!(
            "ZIP 条目数 ({entry_count}) 超过安全上限 ({})",
            limits.max_files
        )));
    }
    let cd_end = cd_offset
        .checked_add(cd_size)
        .ok_or_else(|| InstallerError::InvalidArchive("中央目录偏移溢出".into()))?;
    if cd_end > eocd_pos {
        return Err(InstallerError::InvalidArchive(
            "中央目录超出文件边界".into(),
        ));
    }

    create_synced_directories(dest_dir)?;

    let mut cursor = cd_offset;
    let mut extracted_files = 0usize;
    let mut total_bytes = 0u64;

    for _ in 0..entry_count {
        if cursor + 46 > cd_end {
            return Err(InstallerError::InvalidArchive("中央目录条目截断".into()));
        }
        if read_u32_le(data, cursor)? != CD_SIG {
            return Err(InstallerError::InvalidArchive(
                "中央目录条目标记无效".into(),
            ));
        }
        let version_made_by = read_u16_le(data, cursor + 4)?;
        let method = read_u16_le(data, cursor + 10)?;
        let expected_crc = read_u32_le(data, cursor + 16)?;
        let comp_size = read_u32_le(data, cursor + 20)? as usize;
        let uncomp_size = read_u32_le(data, cursor + 24)? as u64;
        let name_len = read_u16_le(data, cursor + 28)? as usize;
        let extra_len = read_u16_le(data, cursor + 30)? as usize;
        let comment_len = read_u16_le(data, cursor + 32)? as usize;
        let ext_attr = read_u32_le(data, cursor + 38)?;
        let lfh_offset = read_u32_le(data, cursor + 42)? as usize;

        let name_start = cursor + 46;
        let name_end = name_start + name_len;
        if name_end + extra_len + comment_len > cd_end {
            return Err(InstallerError::InvalidArchive("中央目录条目越界".into()));
        }
        let raw_name = std::str::from_utf8(&data[name_start..name_end])
            .map_err(|_| InstallerError::InvalidArchive("ZIP 文件名不是有效 UTF-8".into()))?;

        // Reject Unix symlinks (mode bits in upper 16 bits of external attributes when made on Unix).
        let unix_mode = ext_attr >> 16;
        let made_by_os = version_made_by >> 8;
        if made_by_os == 3 && (unix_mode & 0o170000) == 0o120000 {
            return Err(InstallerError::UnsafePath(format!(
                "拒绝解压包含符号链接的 ZIP 条目: {raw_name}"
            )));
        }

        let is_dir = raw_name.ends_with('/') || raw_name.ends_with('\\');
        let rel_path = sanitize_zip_relative_path(raw_name)?;
        cursor = name_end + extra_len + comment_len;

        if rel_path.as_os_str().is_empty() {
            continue;
        }
        let out_path = dest_dir.join(&rel_path);

        if is_dir {
            create_synced_directories(&out_path)?;
            continue;
        }

        // Read from Local File Header.
        if lfh_offset + 30 > data.len() || read_u32_le(data, lfh_offset)? != LFH_SIG {
            return Err(InstallerError::InvalidArchive(format!(
                "本地文件头无效: {raw_name}"
            )));
        }
        let lfh_name_len = read_u16_le(data, lfh_offset + 26)? as usize;
        let lfh_extra_len = read_u16_le(data, lfh_offset + 28)? as usize;
        let data_start = lfh_offset + 30 + lfh_name_len + lfh_extra_len;
        let data_end = data_start
            .checked_add(comp_size)
            .ok_or_else(|| InstallerError::InvalidArchive("条目数据范围溢出".into()))?;
        if data_end > data.len() {
            return Err(InstallerError::InvalidArchive(format!(
                "条目数据截断: {raw_name}"
            )));
        }
        let compressed = &data[data_start..data_end];

        let remaining_budget = limits.max_total_bytes.saturating_sub(total_bytes);
        if uncomp_size > remaining_budget {
            return Err(InstallerError::InvalidArchive(
                "解压后总字节数超过安全上限（防解压炸弹拦截）".into(),
            ));
        }

        let content: Vec<u8> = match method {
            0 => {
                if compressed.len() as u64 != uncomp_size {
                    return Err(InstallerError::InvalidArchive(format!(
                        "STORED 条目长度不一致: {raw_name}"
                    )));
                }
                compressed.to_vec()
            }
            8 => {
                let mut decoder = DeflateDecoder::new(compressed).take(remaining_budget + 1);
                let mut buf = Vec::with_capacity(uncomp_size.min(4 * 1024 * 1024) as usize);
                decoder.read_to_end(&mut buf).map_err(|e| {
                    InstallerError::InvalidArchive(format!("DEFLATE 解压失败（{raw_name}）: {e}"))
                })?;
                if buf.len() as u64 > remaining_budget {
                    return Err(InstallerError::InvalidArchive(
                        "解压后实际字节数超过安全上限（防解压炸弹拦截）".into(),
                    ));
                }
                if buf.len() as u64 != uncomp_size {
                    return Err(InstallerError::InvalidArchive(format!(
                        "DEFLATE 解压长度与声明不符: {raw_name}"
                    )));
                }
                buf
            }
            other => {
                return Err(InstallerError::InvalidArchive(format!(
                    "不支持的 ZIP 压缩方式 {other}: {raw_name}"
                )));
            }
        };

        let actual_crc = crc32fast::hash(&content);
        if actual_crc != expected_crc {
            return Err(InstallerError::InvalidArchive(format!(
                "ZIP 条目 CRC-32 校验失败: {raw_name}"
            )));
        }

        write_synced_bytes(&out_path, &content)?;
        #[cfg(unix)]
        if made_by_os == 3 && (unix_mode & 0o777) != 0 {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(
                &out_path,
                std::fs::Permissions::from_mode(unix_mode & 0o777),
            )?;
        }

        extracted_files += 1;
        total_bytes += content.len() as u64;
    }

    Ok(ExtractedArchiveSummary {
        extracted_files,
        total_bytes,
    })
}

pub fn extract_zip_file_safely(
    zip_path: &Path,
    dest_dir: &Path,
    limits: ExtractLimits,
) -> Result<ExtractedArchiveSummary> {
    let meta = std::fs::metadata(zip_path)?;
    if meta.len() > limits.max_total_bytes {
        return Err(InstallerError::InvalidArchive(format!(
            "压缩包体积（{} 字节）超过允许上限（{} 字节），已拒绝读取。",
            meta.len(),
            limits.max_total_bytes
        )));
    }
    let bytes = std::fs::read(zip_path)?;
    extract_zip_bytes_safely(&bytes, dest_dir, limits)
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
