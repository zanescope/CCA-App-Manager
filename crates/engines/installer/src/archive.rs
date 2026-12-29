//! Streaming, single-disk ZIP/ZIP64 extraction for portable installations.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::{BTreeMap, HashSet};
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MsixManifestIdentity {
    pub name: String,
    pub version: String,
    pub publisher: Option<String>,
    pub architecture: Option<String>,
    pub has_blockmap: bool,
    pub has_signature: bool,
    pub requires_admin_install: bool,
}

const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;

struct AppxIdentity {
    name: Option<String>,
    version: String,
    publisher: Option<String>,
    architecture: Option<String>,
    requires_admin_install: bool,
}

fn parse_appx_manifest_identity(xml: &str) -> Result<AppxIdentity> {
    let doc = roxmltree::Document::parse(xml).map_err(|_| invalid("AppxManifest.xml 格式无效"))?;
    let package = doc.root_element();
    if !package.has_tag_name("Package") {
        return Err(invalid("AppxManifest.xml 根节点不是 Package"));
    }
    let mut identities = package.children().filter(|node| {
        node.has_tag_name("Identity")
            && node.tag_name().namespace() == package.tag_name().namespace()
    });
    let identity = identities
        .next()
        .ok_or_else(|| invalid("AppxManifest.xml 缺少 <Identity> 节点"))?;
    if identities.next().is_some() {
        return Err(invalid("AppxManifest.xml 包含重复的 <Identity> 节点"));
    }
    let attr = |name: &str| {
        identity
            .attribute(name)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let requires_admin_install = doc.descendants().any(|node| {
        (node.has_tag_name("Capability")
            && node.attribute("Name").is_some_and(|n| {
                let n = n.trim();
                n.eq_ignore_ascii_case("packagedServices")
                    || n.eq_ignore_ascii_case("localSystemServices")
            }))
            || (node.has_tag_name("Extension")
                && node.attribute("Category").is_some_and(|c| {
                    let c = c.trim();
                    c.eq_ignore_ascii_case("windows.service")
                        || c.eq_ignore_ascii_case("windows.driver")
                }))
    });
    Ok(AppxIdentity {
        name: attr("Name"),
        version: attr("Version")
            .ok_or_else(|| invalid("AppxManifest.xml <Identity> 缺少 Version 属性"))?,
        publisher: attr("Publisher"),
        architecture: attr("ProcessorArchitecture"),
        requires_admin_install,
    })
}

/// Manifest identity is a display fact. No signature or publisher
/// verification is implied by this bounded, local metadata read.
pub struct InstalledAppxIdentity {
    pub name: String,
    pub version: String,
    pub architecture: Option<String>,
}

pub fn read_appx_manifest_identity(install_root: &Path) -> Option<InstalledAppxIdentity> {
    let root = tx_engine::checked_path(install_root).ok()?;
    let identity = installed_identity(&root)?;
    Some(InstalledAppxIdentity {
        name: identity.name?,
        version: identity.version,
        architecture: identity.architecture,
    })
}

/// Read only the installed package version for discovery. Partial manifests
/// can provide a version without establishing the package's identity.
pub fn read_appx_manifest_version(install_root: &Path) -> Option<String> {
    Some(installed_identity(install_root)?.version)
}

fn installed_identity(install_root: &Path) -> Option<AppxIdentity> {
    let path = install_root.join("AppxManifest.xml");
    let meta = fs::symlink_metadata(&path).ok()?;
    if !meta.is_file()
        || fs_guard::is_redirect(&path, &meta).ok()?
        || meta.len() > MAX_MANIFEST_BYTES
    {
        return None;
    }
    let mut xml = String::new();
    let bytes = fs_guard::open_read(&path)
        .ok()?
        .take(MAX_MANIFEST_BYTES + 1)
        .read_to_string(&mut xml)
        .ok()?;
    if bytes as u64 > MAX_MANIFEST_BYTES {
        return None;
    }
    let identity = parse_appx_manifest_identity(&xml).ok()?;
    crate::version::is_dotted_version(&identity.version).then_some(identity)
}

/// Inspect a local `.msix` archive read-only (without unpacking its payload) and extract its
/// `<Identity Name/Version/Publisher>` from `AppxManifest.xml` along with signature/blockmap presence.
pub fn inspect_msix_manifest_identity(archive_path: &Path) -> Result<MsixManifestIdentity> {
    inspect_msix(archive_path, None)
}

/// Read the manifest and stream only app/resources/app.asar to a caller-owned
/// sink. The application release can differ from the MSIX version.
pub fn inspect_msix_with_app_asar(
    archive_path: &Path,
    output: &mut dyn Write,
) -> Result<MsixManifestIdentity> {
    inspect_msix(archive_path, Some(output))
}

/// Match only the physical desktop roots. A helper or sidecar can carry an
/// independent Electron release, and a portable ZIP can contain an old APPX
/// manifest left by the packing process.
fn desktop_asar(name: &str) -> bool {
    [
        "resources/app.asar",
        "app/resources/app.asar",
        "Codex.app/Contents/Resources/app.asar",
        "ChatGPT.app/Contents/Resources/app.asar",
        "Claude.app/Contents/Resources/app.asar",
        "Antigravity.app/Contents/Resources/app.asar",
    ]
    .iter()
    .any(|candidate| name.eq_ignore_ascii_case(candidate))
}

/// Return false for valid ZIP distributions without a known desktop root.
pub fn stream_desktop_zip_asar(path: &Path, output: &mut dyn Write) -> Result<bool> {
    Ok(inspect_entries(path, Probe::DesktopZip, Some(output))?.found_asar)
}

#[derive(Clone, Copy)]
enum Probe {
    DesktopZip,
    Msix,
    Bundle,
}

struct InspectedEntries {
    manifest: Option<Vec<u8>>,
    has_blockmap: bool,
    has_signature: bool,
    found_asar: bool,
}

fn inspect_entries(
    archive_path: &Path,
    probe: Probe,
    mut app_asar: Option<&mut dyn Write>,
) -> Result<InspectedEntries> {
    if fs_guard::is_symlink_or_reparse(archive_path)? {
        return Err(InstallerError::UnsafePath(format!(
            "拒绝读取符号链接 ZIP 归档: {}",
            archive_path.display()
        )));
    }
    let file = File::open(archive_path)?;
    let len = file.metadata()?.len();
    let mut directory_buffer = vec![0u8; rawzip::MAX_CENTRAL_DIRECTORY_RECORD_SIZE];
    let (archive, directory_end) =
        open_archive(FileReader::from(file), len, &mut directory_buffer)?;
    let mut local_buffer = vec![0u8; 2 * u16::MAX as usize];
    let mut entries = archive.entries(&mut directory_buffer);
    let mut count = 0u64;
    let mut manifest_bytes: Option<Vec<u8>> = None;
    let mut has_blockmap = false;
    let mut has_signature = false;
    let mut found_asar = false;

    while entries.next_offset() < directory_end {
        let Some(header) = entries.next_entry().map_err(invalid)? else {
            break;
        };
        count += 1;
        if count > DEFAULT_MAX_EXTRACT_FILES as u64 || count > archive.entries_hint() {
            return Err(invalid("ZIP 条目计数无效或超过安全上限"));
        }
        let Ok(name) = std::str::from_utf8(header.file_path().as_bytes()) else {
            continue;
        };
        let name = name.replace('\\', "/");
        let read_asar = app_asar.is_some()
            && match probe {
                Probe::Msix => name.eq_ignore_ascii_case("app/resources/app.asar"),
                Probe::DesktopZip => desktop_asar(&name),
                Probe::Bundle => false,
            };
        let read_manifest = match probe {
            Probe::Msix => name.eq_ignore_ascii_case("AppxManifest.xml"),
            Probe::Bundle => name.eq_ignore_ascii_case("AppxMetadata/AppxBundleManifest.xml"),
            Probe::DesktopZip => false,
        };
        if name.eq_ignore_ascii_case("AppxBlockMap.xml") {
            has_blockmap = true;
        } else if name.eq_ignore_ascii_case("AppxSignature.p7x") {
            has_signature = true;
        } else if read_asar || read_manifest {
            let limit = if read_asar {
                1024 * 1024 * 1024
            } else {
                MAX_MANIFEST_BYTES
            };
            if (read_asar && found_asar) || (!read_asar && manifest_bytes.is_some()) {
                return Err(invalid(format!("ZIP 包含重复的 {name}")));
            }
            if header.uncompressed_size_hint() > limit || header.mode().is_symlink() {
                return Err(invalid(format!("{name} 不是普通文件或体积超过安全上限")));
            }
            if header.flags().is_encrypted()
                || header.flags().is_masked()
                || header.flags().has_strong_encryption()
            {
                return Err(invalid(format!("{name} 已加密，无法校验")));
            }
            let entry = archive.get_entry(header.wayfinder()).map_err(invalid)?;
            if entry.compressed_data_range().1 > archive.directory_offset() {
                return Err(invalid(format!("{name} 条目超出归档边界")));
            }
            let local = entry.local_header(&mut local_buffer).map_err(invalid)?;
            if local.flags() != header.flags()
                || local.compression_method() != header.compression_method()
                || local.file_path().as_bytes() != header.file_path().as_bytes()
            {
                return Err(invalid(format!("{name} 本地头与中央目录不一致")));
            }
            if read_asar {
                stream_entry(entry.reader(), &header, app_asar.as_deref_mut().unwrap())?;
                found_asar = true;
            } else {
                let mut out = Vec::with_capacity(header.uncompressed_size_hint() as usize);
                stream_entry(entry.reader(), &header, &mut out)?;
                manifest_bytes = Some(out);
            }
        }
    }

    if count == 0 || count != archive.entries_hint() || entries.next_offset() > directory_end {
        return Err(invalid("ZIP 中央目录计数或边界无效"));
    }
    Ok(InspectedEntries {
        manifest: manifest_bytes,
        has_blockmap,
        has_signature,
        found_asar,
    })
}

fn inspect_msix(
    archive_path: &Path,
    app_asar: Option<&mut dyn Write>,
) -> Result<MsixManifestIdentity> {
    let required = app_asar.is_some();
    let InspectedEntries {
        manifest: manifest_bytes,
        has_blockmap,
        has_signature,
        found_asar,
    } = inspect_entries(archive_path, Probe::Msix, app_asar)?;
    if required && !found_asar {
        return Err(invalid(
            "MSIX 缺少 app/resources/app.asar，无法核对应用版本",
        ));
    }
    let raw_manifest = manifest_bytes
        .ok_or_else(|| invalid("安装包不是有效的 MSIX（缺少根目录 AppxManifest.xml）"))?;
    let xml = String::from_utf8(raw_manifest)
        .map_err(|_| invalid("AppxManifest.xml 不是有效的 UTF-8 文本"))?;
    let identity = parse_appx_manifest_identity(&xml)?;
    Ok(MsixManifestIdentity {
        name: identity
            .name
            .ok_or_else(|| invalid("AppxManifest.xml <Identity> 缺少 Name 属性"))?,
        version: identity.version,
        publisher: identity.publisher,
        architecture: identity.architecture,
        has_blockmap,
        has_signature,
        requires_admin_install: identity.requires_admin_install,
    })
}

/// Only outer bundle claims. No nested package or signature is attested.
pub struct AppxBundleIdentity {
    pub name: String,
    pub version: String,
    pub architectures: Vec<String>,
}

pub fn inspect_appx_bundle_identity(path: &Path) -> Result<AppxBundleIdentity> {
    let bytes = inspect_entries(path, Probe::Bundle, None)?
        .manifest
        .ok_or_else(|| invalid("缺少 AppxBundleManifest.xml"))?;
    let malformed = || invalid("AppxBundleManifest.xml 身份或应用包声明无效");
    let xml = std::str::from_utf8(&bytes).map_err(|_| malformed())?;
    let doc = roxmltree::Document::parse(xml).map_err(|_| malformed())?;
    let bundle = doc.root_element();
    if !bundle.has_tag_name("Bundle") {
        return Err(malformed());
    }
    let child = |name: &str| {
        let mut nodes = bundle.children().filter(|node| {
            node.has_tag_name(name) && node.tag_name().namespace() == bundle.tag_name().namespace()
        });
        let first = nodes.next().ok_or_else(malformed)?;
        if nodes.next().is_some() {
            return Err(malformed());
        }
        Ok(first)
    };
    let identity = child("Identity")?;
    let attr = |name: &str| {
        identity
            .attribute(name)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
            .ok_or_else(malformed)
    };
    let architectures = child("Packages")?
        .children()
        .filter(|package| {
            package.has_tag_name("Package")
                && package.tag_name().namespace() == bundle.tag_name().namespace()
                && package.attribute("Type") == Some("application")
        })
        .filter_map(|package| package.attribute("Architecture").map(str::to_owned))
        .collect();
    Ok(AppxBundleIdentity {
        name: attr("Name")?,
        version: attr("Version")?,
        architectures,
    })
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

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Strictly percent-decode a single OPC/MSIX ZIP path segment (ISO/IEC 29500-2 Annex A.3).
/// Rejects malformed `%` escapes, encoded path separators (`%2F`/`%5C`), NUL (`%00`), drive colon
/// (`%3A`), ASCII control characters, invalid UTF-8, and encoded `.` / `..` traversal segments.
fn decode_opc_segment(seg: &str) -> Result<String> {
    if !seg.contains('%') {
        return Ok(seg.to_string());
    }
    let bytes = seg.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let (Some(&h1), Some(&h2)) = (bytes.get(i + 1), bytes.get(i + 2)) else {
                return Err(InstallerError::UnsafePath(format!(
                    "OPC/MSIX 条目包含截断的百分号编码: {seg}"
                )));
            };
            let (Some(hi), Some(lo)) = (hex_nibble(h1), hex_nibble(h2)) else {
                return Err(InstallerError::UnsafePath(format!(
                    "OPC/MSIX 条目包含非法百分号编码: {seg}"
                )));
            };
            let decoded = (hi << 4) | lo;
            if decoded == 0
                || decoded == b'/'
                || decoded == b'\\'
                || decoded == b':'
                || decoded < 0x20
                || decoded == 0x7F
            {
                return Err(InstallerError::UnsafePath(format!(
                    "OPC/MSIX 条目解码后包含禁止字符（0x{decoded:02x}）: {seg}"
                )));
            }
            out.push(decoded);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    let decoded = String::from_utf8(out).map_err(|_| {
        InstallerError::UnsafePath(format!("OPC/MSIX 条目解码后不是有效 UTF-8: {seg}"))
    })?;
    if decoded == "." || decoded == ".." {
        return Err(InstallerError::UnsafePath(format!(
            "检测到经百分号编码的路径遍历段: {seg}"
        )));
    }
    Ok(decoded)
}

/// Decode OPC/MSIX percent-encoded ZIP entry names (e.g. `%40worklouder` -> `@worklouder`,
/// `%24foo` -> `$foo`) segment-by-segment BEFORE path sanitization.
fn decode_opc_zip_path(raw_name: &str) -> Result<String> {
    if raw_name.is_empty() || raw_name.contains('\0') {
        return Err(InstallerError::UnsafePath("ZIP 条目路径非法".into()));
    }
    if raw_name.starts_with('/') || raw_name.starts_with('\\') {
        return Err(InstallerError::UnsafePath(format!(
            "拒绝包含绝对路径的 ZIP 条目: {raw_name}"
        )));
    }
    let normalized = raw_name.replace('\\', "/");
    let trailing_slash = normalized.ends_with('/');
    let mut decoded_segments = Vec::new();
    for seg in normalized.split('/') {
        if seg.is_empty() {
            continue;
        }
        decoded_segments.push(decode_opc_segment(seg)?);
    }
    let mut joined = decoded_segments.join("/");
    if trailing_slash && !joined.is_empty() {
        joined.push('/');
    }
    Ok(joined)
}

fn normalized_collision_key(rel: &Path) -> String {
    let posix = rel.to_string_lossy().replace('\\', "/");
    #[cfg(windows)]
    {
        posix.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        posix
    }
}

/// Pre-scan the central directory to detect OPC/MSIX packages (containing BOTH root-level
/// `[Content_Types].xml` and `AppxManifest.xml`) so ordinary plain ZIPs NEVER percent-decode
/// literal `%XX` filenames.
fn detect_opc_msix_archive<R: ReaderAt>(
    archive: &ZipArchive<R>,
    directory_end: u64,
    limits: ExtractLimits,
    directory_buffer: &mut [u8],
) -> Result<bool> {
    let mut has_content_types = false;
    let mut has_appx_manifest = false;
    let mut entries = archive.entries(directory_buffer);
    let mut count = 0u64;
    while entries.next_offset() < directory_end {
        let Some(header) = entries.next_entry().map_err(invalid)? else {
            break;
        };
        count += 1;
        if count > limits.max_files as u64 || count > archive.entries_hint() {
            return Err(invalid("ZIP 条目计数无效或超过安全上限"));
        }
        if let Ok(name) = std::str::from_utf8(header.file_path().as_bytes()) {
            if !name.contains(['/', '\\']) {
                if name.eq_ignore_ascii_case("[Content_Types].xml") {
                    has_content_types = true;
                } else if name.eq_ignore_ascii_case("AppxManifest.xml") {
                    has_appx_manifest = true;
                }
            }
        }
        if has_content_types && has_appx_manifest {
            return Ok(true);
        }
    }
    Ok(false)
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
    let is_opc_msix =
        detect_opc_msix_archive(&archive, directory_end, limits, &mut directory_buffer)?;
    reject_symlink_chain_within(dest, dest)?;
    create_synced_directories(dest)?;
    // Canonicalize `dest` so Windows receives a `\\?\` verbatim path, avoiding legacy MAX_PATH
    // (260-char) failures on deep MSIX `app.asar.unpacked/node_modules/...` staging paths.
    let dest = fs::canonicalize(dest)?;
    let mut entries = archive.entries(&mut directory_buffer);
    let mut local_buffer = vec![0; 2 * u16::MAX as usize];
    let mut seen_files: HashSet<String> = HashSet::new();
    let mut seen_dirs: HashSet<String> = HashSet::new();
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
        let dir = name.ends_with(['/', '\\']);
        let effective_name = if is_opc_msix {
            std::borrow::Cow::Owned(decode_opc_zip_path(name)?)
        } else {
            std::borrow::Cow::Borrowed(name)
        };
        let rel = sanitize_zip_relative_path(&effective_name)?;
        if header.mode().is_symlink() {
            return Err(InstallerError::UnsafePath(format!(
                "拒绝解压符号链接: {name}"
            )));
        }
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
        reject_symlink_chain_within(&dest, &path)?;
        if dir || rel.as_os_str().is_empty() {
            if !rel.as_os_str().is_empty() {
                let key = normalized_collision_key(&rel);
                if seen_files.contains(&key) {
                    return Err(invalid(format!("ZIP 目录条目与已解压文件冲突: {name}")));
                }
                seen_dirs.insert(key);
            }
            if header.uncompressed_size_hint() != 0 {
                return Err(invalid("ZIP 目录不可含文件正文"));
            }
            stream_entry(input, &header, io::sink())?;
            create_synced_directories(&path)?;
        } else {
            let key = normalized_collision_key(&rel);
            if seen_dirs.contains(&key) || !seen_files.insert(key) {
                return Err(invalid(format!(
                    "ZIP 条目解压路径存在重复或编码/大小写碰撞: {name}"
                )));
            }
            let mut ancestor = rel.parent();
            while let Some(dir_rel) = ancestor.filter(|p| !p.as_os_str().is_empty()) {
                let dir_key = normalized_collision_key(dir_rel);
                if seen_files.contains(&dir_key) {
                    return Err(invalid(format!("ZIP 父目录与已解压文件冲突: {name}")));
                }
                seen_dirs.insert(dir_key);
                ancestor = dir_rel.parent();
            }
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

    #[test]
    fn opc_msix_archive_decodes_percent_encoded_entries_and_plain_zip_stays_literal() {
        let mut msix_files = BTreeMap::new();
        msix_files.insert("[Content_Types].xml".into(), b"<Types/>".to_vec());
        msix_files.insert("AppxManifest.xml".into(), b"<Package/>".to_vec());
        msix_files.insert(
            "app/resources/app.asar.unpacked/node_modules/%40worklouder/device-kit-oai/node_modules/%40serialport/bindings-cpp/build/Release/bindings.node".into(),
            b"MZ-native-addon".to_vec(),
        );
        msix_files.insert(
            "app/resources/%24special/%E4%B8%AD%E6%96%87.txt".into(),
            b"utf8-ok".to_vec(),
        );
        let msix_bytes = build_zip_from_files(&msix_files).unwrap();
        let dest = std::env::temp_dir().join(format!(
            "cca-opc-decode-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let summary =
            extract_zip_bytes_safely(&msix_bytes, &dest, ExtractLimits::default()).unwrap();
        assert_eq!(summary.extracted_files, 4);
        assert_eq!(
            fs::read(dest.join(
                "app/resources/app.asar.unpacked/node_modules/@worklouder/device-kit-oai/node_modules/@serialport/bindings-cpp/build/Release/bindings.node"
            ))
            .unwrap(),
            b"MZ-native-addon"
        );
        assert_eq!(
            fs::read(dest.join("app/resources/$special/中文.txt")).unwrap(),
            b"utf8-ok"
        );
        assert!(!dest
            .join("app/resources/app.asar.unpacked/node_modules/%40worklouder")
            .exists());
        fs::remove_dir_all(&dest).unwrap();

        // Plain ZIP without OPC markers must preserve literal `%40` names unchanged.
        let mut plain_files = BTreeMap::new();
        plain_files.insert("dir/%40literal/file.txt".into(), b"plain".to_vec());
        let plain_bytes = build_zip_from_files(&plain_files).unwrap();
        let plain_dest = std::env::temp_dir().join(format!(
            "cca-plain-pct-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        extract_zip_bytes_safely(&plain_bytes, &plain_dest, ExtractLimits::default()).unwrap();
        assert_eq!(
            fs::read(plain_dest.join("dir/%40literal/file.txt")).unwrap(),
            b"plain"
        );
        fs::remove_dir_all(&plain_dest).unwrap();
    }

    #[test]
    fn opc_msix_archive_rejects_encoded_traversal_separators_nul_and_collisions() {
        let bad_entries = [
            "%2e%2e/escape.txt",
            "app/%2e/same.txt",
            "app/sub%2fevil.txt",
            "app/sub%5cevil.txt",
            "app/bad%00name.txt",
            "app/C%3a/evil.txt",
            "app/ctrl%0a.txt",
            "app/truncated%2",
            "app/invalid%ZZ.txt",
            "app/nonutf8%FF.txt",
        ];
        for bad in bad_entries {
            let mut files = BTreeMap::new();
            files.insert("[Content_Types].xml".into(), b"<Types/>".to_vec());
            files.insert("AppxManifest.xml".into(), b"<Package/>".to_vec());
            files.insert(bad.into(), b"x".to_vec());
            let bytes = build_zip_from_files(&files).unwrap();
            let dest = std::env::temp_dir().join(format!(
                "cca-opc-bad-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            let err = extract_zip_bytes_safely(&bytes, &dest, ExtractLimits::default())
                .expect_err(&format!("must reject dangerous OPC entry {bad}"));
            assert!(
                matches!(err, InstallerError::UnsafePath(_)),
                "expected UnsafePath for {bad}, got {err:?}"
            );
            let _ = fs::remove_dir_all(&dest);
        }

        // Encoded collision (`@scope/a.txt` + `%40scope/a.txt`) must be rejected.
        let mut colliding = BTreeMap::new();
        colliding.insert("[Content_Types].xml".into(), b"<Types/>".to_vec());
        colliding.insert("AppxManifest.xml".into(), b"<Package/>".to_vec());
        colliding.insert("app/@scope/a.txt".into(), b"first".to_vec());
        colliding.insert("app/%40scope/a.txt".into(), b"second".to_vec());
        let bytes = build_zip_from_files(&colliding).unwrap();
        let dest = std::env::temp_dir().join(format!(
            "cca-opc-collide-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let err = extract_zip_bytes_safely(&bytes, &dest, ExtractLimits::default())
            .expect_err("must reject decoded OPC path collision");
        assert!(matches!(err, InstallerError::InvalidArchive(_)));
        let _ = fs::remove_dir_all(&dest);
    }

    #[test]
    fn manifest_identity_ignores_comments_nested_and_foreign_elements() {
        let xml = r#"<Package xmlns="urn:msix" xmlns:other="urn:other">
            <!-- <Identity Name="comment" Version="99.0"/> -->
            <Properties><Identity Name="nested" Version="98.0"/></Properties>
            <other:Identity Name="extension" Version="97.0"/>
            <Identity Name='App' Version = '1.2.3.4' Publisher='CN=A &amp; B'/>
        </Package>"#;
        let id = parse_appx_manifest_identity(xml).unwrap();
        assert_eq!(id.name.as_deref(), Some("App"));
        assert_eq!(id.version, "1.2.3.4");
        assert_eq!(id.publisher.as_deref(), Some("CN=A & B"));
        assert!(parse_appx_manifest_identity(
            "<Package><Identity Version='1'/><Identity Version='2'/></Package>"
        )
        .is_err());
    }

    #[test]
    fn inspect_msix_manifest_identity_reads_identity_without_unpacking_payload() {
        let mut files = BTreeMap::new();
        files.insert("[Content_Types].xml".into(), b"<Types/>".to_vec());
        files.insert(
            "AppxManifest.xml".into(),
            br#"<?xml version="1.0" encoding="utf-8"?>
<Package>
  <Identity Name="OpenAI.Codex" ProcessorArchitecture="x64" Version="26.1209.2433.0" Publisher="CN=50BDFD77-8903-4850-9FFE-6E8522F64D5B" />
</Package>"#
                .to_vec(),
        );
        files.insert("AppxBlockMap.xml".into(), b"<BlockMap/>".to_vec());
        files.insert("AppxSignature.p7x".into(), b"sig".to_vec());
        // Incompressible payload larger than 65,557 bytes (FIXED EOCD + u16::MAX) exercises the full tail buffer.
        let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
        let incompressible: Vec<u8> = (0..80 * 1024)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state & 0xFF) as u8
            })
            .collect();
        files.insert("app/resources/app.asar".into(), incompressible);
        let bytes = build_zip_from_files(&files).unwrap();
        assert!(bytes.len() > 65_557);
        let msix_path = std::env::temp_dir().join(format!(
            "cca-msix-inspect-{}-{}.msix",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::write(&msix_path, &bytes).unwrap();

        let id = inspect_msix_manifest_identity(&msix_path).expect("must parse MSIX identity");
        assert_eq!(id.name, "OpenAI.Codex");
        assert_eq!(id.version, "26.1209.2433.0");
        assert_eq!(
            id.publisher.as_deref(),
            Some("CN=50BDFD77-8903-4850-9FFE-6E8522F64D5B")
        );
        assert!(id.has_blockmap);
        assert!(id.has_signature);
        assert!(!id.requires_admin_install);

        let mut elevated_files = files.clone();
        elevated_files.insert(
            "AppxManifest.xml".into(),
            br#"<?xml version="1.0" encoding="utf-8"?>
<Package xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10"
         xmlns:rescap="http://schemas.microsoft.com/appx/manifest/foundation/windows10/restrictedcapabilities"
         xmlns:desktop6="http://schemas.microsoft.com/appx/manifest/desktop/windows10/6">
  <Identity Name="OpenAI.Codex" Version="26.1212.5555.0" Publisher="CN=50BDFD77-8903-4850-9FFE-6E8522F64D5B" />
  <Applications>
    <Application Id="App" Executable="app\ChatGPT.exe">
      <Extensions>
        <desktop6:Extension Category="windows.service" Executable="app\resources\codex-windows-sandbox-service.exe" EntryPoint="Windows.FullTrustApplication">
          <desktop6:Service Name="CodexSandboxService.OpenAI.Codex" StartupType="auto" StartAccount="localSystem" />
        </desktop6:Extension>
      </Extensions>
    </Application>
  </Applications>
  <Capabilities>
    <rescap:Capability Name="runFullTrust" />
    <rescap:Capability Name="packagedServices" />
  </Capabilities>
</Package>"#
                .to_vec(),
        );
        fs::write(&msix_path, build_zip_from_files(&elevated_files).unwrap()).unwrap();
        let elevated_id = inspect_msix_manifest_identity(&msix_path).unwrap();
        assert!(elevated_id.requires_admin_install);

        files.insert("appxmanifest.xml".into(), files["AppxManifest.xml"].clone());
        fs::write(&msix_path, build_zip_from_files(&files).unwrap()).unwrap();
        assert!(matches!(
            inspect_msix_manifest_identity(&msix_path),
            Err(InstallerError::InvalidArchive(_))
        ));

        let _ = fs::remove_file(&msix_path);
    }

    #[test]
    #[ignore = "Set CCA_LIVE_CODEX_MSIX to verify inspect_msix_manifest_identity against a real 700+ MiB MSIX"]
    fn live_inspect_real_codex_msix_manifest_identity() {
        let path = PathBuf::from(
            std::env::var("CCA_LIVE_CODEX_MSIX").expect("CCA_LIVE_CODEX_MSIX must be set"),
        );
        let id = inspect_msix_manifest_identity(&path).expect("must inspect real MSIX");
        assert_eq!(id.name, "OpenAI.Codex");
        assert!(!id.version.is_empty());
        assert!(id.has_blockmap);
        assert!(id.has_signature);
    }
}
