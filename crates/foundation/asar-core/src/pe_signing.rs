//! Strict PE/COFF post-pack Authenticode verification for unpacked Electron sidecars.
//!
//! Official Windows Electron installers (e.g. Squirrel/NSIS Claude Desktop) frequently
//! code-sign native PE binaries (`.node`, `.dll`, `.exe`) inside `app.asar.unpacked/`
//! **after** Electron packs `app.asar`:
//! - Unsigned-at-pack binaries get a trailing `WIN_CERTIFICATE` PKCS#7 blob appended at EOF,
//!   updating only `OptionalHeader.CheckSum` (4 bytes) and `DataDirectory[SECURITY]` (8 bytes)
//!   plus optional 0..7 zero-alignment bytes. Stripping those exact fields reproduces the
//!   ASAR header's SHA-256 & 4 MiB block integrity bit-for-bit.
//! - Already-signed third-party binaries (e.g. Microsoft `OpenConsole.exe`, `conpty.dll`,
//!   `msalruntime.dll`) get dual-signed (`signtool /as`), growing ONLY the existing
//!   `WIN_CERTIFICATE` table at `cert_off` (`cert_off + 8 <= meta.size < disk_len`).
//!   Those require caller-supplied OS Authenticode verification (fail-closed by default).
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};

#[cfg(test)]
use sha2::{Digest, Sha256};
use tx_engine::hash::Sha256Hasher;

use crate::parser::{copy_verified, AsarEntryMeta};

const MAX_PE_CERT_TABLE_BYTES: usize = 512 * 1024;
const MAX_PE_OPTIONAL_HEADER_BYTES: usize = 64 * 1024;
const MAX_PE_SECTIONS: usize = 1024;
const PE32_MAGIC: u16 = 0x010b;
const PE32_PLUS_MAGIC: u16 = 0x020b;
const IMAGE_DIRECTORY_ENTRY_SECURITY: usize = 4;
const WIN_CERT_REVISION_2_0: u16 = 0x0200;
const WIN_CERT_TYPE_PKCS_SIGNED_DATA: u16 = 0x0002;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PostPackPeStatus {
    /// Failed strict PE structure, certificate layout, Authenticode digest, or pre-sign integrity.
    Rejected,
    /// Unsigned-at-pack PE signed post-pack whose masked `[0..meta.size]` bytes match
    /// `meta.integrity` (SHA-256 + 4 MiB block digests) bit-for-bit.
    VerifiedByPreSignIntegrity,
    /// Structurally valid post-pack signed/dual-signed PE whose Authenticode digest matches its
    /// `WIN_CERTIFICATE` PKCS#7 blob, requiring OS Authenticode signature verification by caller.
    RequiresOsAuthenticodeVerification,
}

#[derive(Debug, Clone, Copy)]
struct PeSecurityLayout {
    checksum_off: usize,
    sec_dd_off: usize,
    cert_off: usize,
    cert_size: usize,
}

fn read_u16_le(bytes: &[u8], off: usize) -> Option<u16> {
    let slice: [u8; 2] = bytes.get(off..off + 2)?.try_into().ok()?;
    Some(u16::from_le_bytes(slice))
}

fn read_u32_le(bytes: &[u8], off: usize) -> Option<u32> {
    let slice: [u8; 4] = bytes.get(off..off + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(slice))
}

fn parse_pe_security_layout(file: &mut File, disk_len: usize) -> Option<PeSecurityLayout> {
    if disk_len < 0x40 {
        return None;
    }
    file.seek(SeekFrom::Start(0)).ok()?;
    let mut dos = [0u8; 0x40];
    file.read_exact(&mut dos).ok()?;
    if &dos[0..2] != b"MZ" {
        return None;
    }
    let e_lfanew = read_u32_le(&dos, 0x3c)? as usize;
    if e_lfanew < 0x40 || e_lfanew.checked_add(24)? > disk_len {
        return None;
    }

    file.seek(SeekFrom::Start(e_lfanew as u64)).ok()?;
    let mut coff = [0u8; 24];
    file.read_exact(&mut coff).ok()?;
    if &coff[0..4] != b"PE\0\0" {
        return None;
    }
    let num_sections = read_u16_le(&coff, 6)? as usize;
    let opt_size = read_u16_le(&coff, 20)? as usize;
    if num_sections > MAX_PE_SECTIONS || opt_size > MAX_PE_OPTIONAL_HEADER_BYTES {
        return None;
    }

    let opt_off = e_lfanew.checked_add(24)?;
    let opt_end = opt_off.checked_add(opt_size)?;
    let sections_bytes = num_sections.checked_mul(40)?;
    let sections_end = opt_end.checked_add(sections_bytes)?;
    if sections_end > disk_len {
        return None;
    }

    let mut opt = vec![0u8; opt_size];
    file.read_exact(&mut opt).ok()?;
    let magic = read_u16_le(&opt, 0)?;
    let (num_rva_rel, dd_rel) = match magic {
        PE32_MAGIC if opt_size >= 96 => (92usize, 96usize),
        PE32_PLUS_MAGIC if opt_size >= 112 => (108usize, 112usize),
        _ => return None,
    };
    let checksum_off = opt_off.checked_add(64)?;
    let num_rva_and_sizes = read_u32_le(&opt, num_rva_rel)?;
    if (num_rva_and_sizes as usize) <= IMAGE_DIRECTORY_ENTRY_SECURITY {
        return None;
    }
    let sec_dd_rel = dd_rel.checked_add(IMAGE_DIRECTORY_ENTRY_SECURITY * 8)?;
    if sec_dd_rel.checked_add(8)? > opt_size {
        return None;
    }
    let sec_dd_off = opt_off.checked_add(sec_dd_rel)?;
    let cert_off = read_u32_le(&opt, sec_dd_rel)? as usize;
    let cert_size = read_u32_le(&opt, sec_dd_rel + 4)? as usize;

    if cert_off < sections_end || !(8..=MAX_PE_CERT_TABLE_BYTES).contains(&cert_size) {
        return None;
    }
    if cert_off.checked_add(cert_size)? != disk_len {
        return None;
    }

    // Ensure the certificate table lies strictly after all raw PE sections.
    let mut sections = vec![0u8; sections_bytes];
    file.read_exact(&mut sections).ok()?;
    for sec in sections.as_chunks::<40>().0 {
        let raw_size = read_u32_le(sec, 16)? as usize;
        let raw_ptr = read_u32_le(sec, 20)? as usize;
        if raw_size > 0 && raw_ptr.checked_add(raw_size)? > cert_off {
            return None;
        }
    }

    Some(PeSecurityLayout {
        checksum_off,
        sec_dd_off,
        cert_off,
        cert_size,
    })
}

fn parse_der_sequence_total_len(bytes: &[u8]) -> Option<usize> {
    if bytes.len() < 2 || bytes[0] != 0x30 {
        return None;
    }
    let (hdr_len, content_len) = if bytes[1] < 0x80 {
        (2usize, bytes[1] as usize)
    } else {
        let n = (bytes[1] & 0x7f) as usize;
        if n == 0 || n > 4 || 2 + n > bytes.len() || bytes[2] == 0 {
            return None;
        }
        let mut len = 0usize;
        for &b in &bytes[2..2 + n] {
            len = (len << 8) | (b as usize);
        }
        if len < 0x80 {
            return None;
        }
        (2 + n, len)
    };
    let total = hdr_len.checked_add(content_len)?;
    (total <= bytes.len()).then_some(total)
}

fn validate_win_certificate_and_digest(cert_blob: &[u8], pe_auth_sha256: &[u8; 32]) -> bool {
    if cert_blob.len() < 8 {
        return false;
    }
    let Some(dw_length) = read_u32_le(cert_blob, 0).map(|v| v as usize) else {
        return false;
    };
    let Some(w_revision) = read_u16_le(cert_blob, 4) else {
        return false;
    };
    let Some(w_cert_type) = read_u16_le(cert_blob, 6) else {
        return false;
    };
    if w_revision != WIN_CERT_REVISION_2_0 || w_cert_type != WIN_CERT_TYPE_PKCS_SIGNED_DATA {
        return false;
    }
    if dw_length < 8 || dw_length > cert_blob.len() {
        return false;
    }
    if ((dw_length + 7) & !7) != cert_blob.len() {
        return false;
    }
    let Some(der_total) = parse_der_sequence_total_len(&cert_blob[8..dw_length]) else {
        return false;
    };
    if !cert_blob[8 + der_total..].iter().all(|&b| b == 0) {
        return false;
    }
    // Verify PKCS#7 SpcIndirectDataContent commits to this PE's Authenticode SHA-256 digest
    // encoded as ASN.1 DER OCTET STRING (0x04, 0x20, <32-byte digest>).
    let mut needle = [0u8; 34];
    needle[0] = 0x04;
    needle[1] = 0x20;
    needle[2..].copy_from_slice(pe_auth_sha256);
    memchr::memmem::find(&cert_blob[8..8 + der_total], &needle).is_some()
}

fn hash_file_range(
    file: &mut File,
    start: usize,
    end: usize,
    hasher: &mut Sha256Hasher,
) -> io::Result<()> {
    if start >= end {
        return Ok(());
    }
    file.seek(SeekFrom::Start(start as u64))?;
    let mut remaining = end - start;
    let mut buf = [0u8; 64 * 1024];
    while remaining > 0 {
        let want = remaining.min(buf.len());
        file.read_exact(&mut buf[..want])?;
        hasher.update(&buf[..want]);
        remaining -= want;
    }
    Ok(())
}

fn compute_pe_authenticode_sha256(
    file: &mut File,
    layout: &PeSecurityLayout,
) -> io::Result<[u8; 32]> {
    let mut hasher = Sha256Hasher::default();
    hash_file_range(file, 0, layout.checksum_off, &mut hasher)?;
    hash_file_range(
        file,
        layout.checksum_off + 4,
        layout.sec_dd_off,
        &mut hasher,
    )?;
    hash_file_range(file, layout.sec_dd_off + 8, layout.cert_off, &mut hasher)?;
    Ok(hasher.finish_bytes())
}

fn apply_patch(buf: &mut [u8], window_start: usize, patch_start: usize, patch: &[u8]) {
    let window_end = window_start + buf.len();
    let patch_end = patch_start + patch.len();
    let start = window_start.max(patch_start);
    let end = window_end.min(patch_end);
    if start < end {
        buf[start - window_start..end - window_start]
            .copy_from_slice(&patch[start - patch_start..end - patch_start]);
    }
}

struct MaskedPeReader<'a> {
    file: &'a mut File,
    pos: usize,
    len: usize,
    checksum_off: usize,
    checksum_bytes: [u8; 4],
    sec_dd_off: usize,
}

impl<'a> MaskedPeReader<'a> {
    fn new(
        file: &'a mut File,
        len: usize,
        checksum_off: usize,
        checksum_bytes: [u8; 4],
        sec_dd_off: usize,
    ) -> io::Result<Self> {
        file.seek(SeekFrom::Start(0))?;
        Ok(Self {
            file,
            pos: 0,
            len,
            checksum_off,
            checksum_bytes,
            sec_dd_off,
        })
    }
}

impl Read for MaskedPeReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let remaining = self.len.saturating_sub(self.pos);
        if remaining == 0 {
            return Ok(0);
        }
        let want = buf.len().min(remaining);
        let n = self.file.read(&mut buf[..want])?;
        if n == 0 {
            return Ok(0);
        }
        apply_patch(
            &mut buf[..n],
            self.pos,
            self.checksum_off,
            &self.checksum_bytes,
        );
        apply_patch(&mut buf[..n], self.pos, self.sec_dd_off, &[0u8; 8]);
        self.pos += n;
        Ok(n)
    }
}

fn compute_pre_sign_pe_checksum(
    file: &mut File,
    pre_sign_len: usize,
    checksum_off: usize,
    sec_dd_off: usize,
) -> io::Result<u32> {
    let mut reader = MaskedPeReader::new(file, pre_sign_len, checksum_off, [0u8; 4], sec_dd_off)?;
    let mut sum: u64 = 0;
    let mut carry: Option<u8> = None;
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        let mut idx = 0usize;
        if let Some(prev) = carry.take() {
            let word = u16::from_le_bytes([prev, buf[0]]);
            sum += u64::from(word);
            sum = (sum & 0xffff) + (sum >> 16);
            idx = 1;
        }
        while idx + 1 < n {
            let word = u16::from_le_bytes([buf[idx], buf[idx + 1]]);
            sum += u64::from(word);
            sum = (sum & 0xffff) + (sum >> 16);
            idx += 2;
        }
        if idx < n {
            carry = Some(buf[idx]);
        }
    }
    if let Some(last) = carry {
        sum += u64::from(last);
        sum = (sum & 0xffff) + (sum >> 16);
    }
    sum = (sum & 0xffff) + (sum >> 16);
    Ok((sum as u32).wrapping_add(pre_sign_len as u32))
}

pub(crate) fn inspect_post_pack_signed_pe(
    file: &mut File,
    disk_len: usize,
    meta: &AsarEntryMeta,
) -> PostPackPeStatus {
    if disk_len <= meta.size {
        return PostPackPeStatus::Rejected;
    }
    let Some(layout) = parse_pe_security_layout(file, disk_len) else {
        return PostPackPeStatus::Rejected;
    };

    let mut cert_blob = vec![0u8; layout.cert_size];
    if file.seek(SeekFrom::Start(layout.cert_off as u64)).is_err()
        || file.read_exact(&mut cert_blob).is_err()
    {
        return PostPackPeStatus::Rejected;
    }
    let Ok(pe_auth_sha256) = compute_pe_authenticode_sha256(file, &layout) else {
        return PostPackPeStatus::Rejected;
    };
    if !validate_win_certificate_and_digest(&cert_blob, &pe_auth_sha256) {
        return PostPackPeStatus::Rejected;
    }

    // Case 1: PE was unsigned when packed into ASAR; post-pack signing appended optional 0..7
    // zero-padding bytes + WIN_CERTIFICATE at `cert_off`.
    if meta.size <= layout.cert_off && layout.cert_off - meta.size < 8 {
        let pad_len = layout.cert_off - meta.size;
        if pad_len > 0 {
            let mut pad = [0u8; 7];
            if file.seek(SeekFrom::Start(meta.size as u64)).is_err()
                || file.read_exact(&mut pad[..pad_len]).is_err()
                || !pad[..pad_len].iter().all(|&b| b == 0)
            {
                return PostPackPeStatus::Rejected;
            }
        }
        if meta.integrity.is_some() {
            // Standard unsigned build (CheckSum == 0, Security DD == 0 before signing).
            if let Ok(mut masked) = MaskedPeReader::new(
                file,
                meta.size,
                layout.checksum_off,
                [0u8; 4],
                layout.sec_dd_off,
            ) {
                if copy_verified(meta, &mut masked, &mut io::sink()).is_ok() {
                    return PostPackPeStatus::VerifiedByPreSignIntegrity;
                }
            }
            // `/RELEASE`-linked unsigned build that already carried a deterministic PE checksum.
            if let Ok(pre_csum) = compute_pre_sign_pe_checksum(
                file,
                meta.size,
                layout.checksum_off,
                layout.sec_dd_off,
            ) {
                if let Ok(mut masked) = MaskedPeReader::new(
                    file,
                    meta.size,
                    layout.checksum_off,
                    pre_csum.to_le_bytes(),
                    layout.sec_dd_off,
                ) {
                    if copy_verified(meta, &mut masked, &mut io::sink()).is_ok() {
                        return PostPackPeStatus::VerifiedByPreSignIntegrity;
                    }
                }
            }
            // Hard-reject any content mismatch in `[0..meta.size]`.
            return PostPackPeStatus::Rejected;
        }
        return PostPackPeStatus::RequiresOsAuthenticodeVerification;
    }

    // Case 2: PE already carried a certificate table at `cert_off` when packed, and post-pack
    // dual-signing (`signtool /as`) or re-signing grew ONLY the certificate table.
    if layout
        .cert_off
        .checked_add(8)
        .is_some_and(|min| meta.size >= min)
        && meta.size < disk_len
        && (meta.size - layout.cert_off) <= MAX_PE_CERT_TABLE_BYTES
    {
        return PostPackPeStatus::RequiresOsAuthenticodeVerification;
    }

    PostPackPeStatus::Rejected
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::AsarFixtureBuilder;
    use crate::parse_asar_file;
    use std::fs;
    use std::path::PathBuf;

    fn fresh_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cca-asar-pe-signing-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn encode_der_len(len: usize) -> Vec<u8> {
        if len < 0x80 {
            vec![len as u8]
        } else {
            let mut bytes = Vec::new();
            let mut v = len;
            while v > 0 {
                bytes.push((v & 0xff) as u8);
                v >>= 8;
            }
            bytes.reverse();
            let mut out = Vec::with_capacity(1 + bytes.len());
            out.push(0x80 | (bytes.len() as u8));
            out.extend_from_slice(&bytes);
            out
        }
    }

    /// Build a minimal valid PE32+ (64-bit) image with 1 section and zeroed CheckSum & Security DD.
    fn build_unsigned_pe64(payload_len: usize) -> Vec<u8> {
        let e_lfanew = 0x80usize;
        let opt_size = 240usize; // standard PE32+ OptionalHeader with 16 data directories
        let sections_off = e_lfanew + 24 + opt_size;
        let raw_ptr = 0x200usize;
        let raw_size = payload_len.max(0x200);
        let mut pe = vec![0u8; raw_ptr + raw_size];
        pe[0..2].copy_from_slice(b"MZ");
        pe[0x3c..0x40].copy_from_slice(&(e_lfanew as u32).to_le_bytes());
        pe[e_lfanew..e_lfanew + 4].copy_from_slice(b"PE\0\0");
        pe[e_lfanew + 6..e_lfanew + 8].copy_from_slice(&1u16.to_le_bytes()); // NumberOfSections
        pe[e_lfanew + 20..e_lfanew + 22].copy_from_slice(&(opt_size as u16).to_le_bytes());
        let opt_off = e_lfanew + 24;
        pe[opt_off..opt_off + 2].copy_from_slice(&PE32_PLUS_MAGIC.to_le_bytes());
        pe[opt_off + 108..opt_off + 112].copy_from_slice(&16u32.to_le_bytes()); // NumberOfRvaAndSizes
                                                                                // Section header #0 (`.text`)
        pe[sections_off..sections_off + 5].copy_from_slice(b".text");
        pe[sections_off + 16..sections_off + 20].copy_from_slice(&(raw_size as u32).to_le_bytes());
        pe[sections_off + 20..sections_off + 24].copy_from_slice(&(raw_ptr as u32).to_le_bytes());
        for (i, b) in pe[raw_ptr..].iter_mut().enumerate() {
            *b = ((i * 31 + 7) & 0xff) as u8;
        }
        pe
    }

    /// Sign a synthetic PE64 by writing CheckSum, Security DataDirectory, and a structurally valid
    /// WIN_CERTIFICATE DER SEQUENCE containing the real Authenticode SHA-256 digest of the PE.
    fn sign_synthetic_pe64(unsigned_pe: &[u8], extra_cert_bytes: usize) -> Vec<u8> {
        let e_lfanew = read_u32_le(unsigned_pe, 0x3c).unwrap() as usize;
        let opt_off = e_lfanew + 24;
        let checksum_off = opt_off + 64;
        let sec_dd_off = opt_off + 112 + IMAGE_DIRECTORY_ENTRY_SECURITY * 8;

        let mut out = unsigned_pe.to_vec();
        // Pad to 8-byte boundary before WIN_CERTIFICATE.
        while !out.len().is_multiple_of(8) {
            out.push(0);
        }
        let cert_off = out.len();

        let mut hasher = Sha256::new();
        hasher.update(&out[..checksum_off]);
        hasher.update(&out[checksum_off + 4..sec_dd_off]);
        hasher.update(&out[sec_dd_off + 8..cert_off]);
        let digest: [u8; 32] = hasher.finalize().into();

        // Build DER SEQUENCE containing OCTET STRING(digest) + deterministic filler bytes.
        let mut content = Vec::with_capacity(34 + extra_cert_bytes);
        content.push(0x04);
        content.push(0x20);
        content.extend_from_slice(&digest);
        content.extend(std::iter::repeat_n(0x31u8, extra_cert_bytes));
        let mut der = Vec::new();
        der.push(0x30);
        der.extend_from_slice(&encode_der_len(content.len()));
        der.extend_from_slice(&content);

        let dw_length = 8 + der.len();
        let cert_size = (dw_length + 7) & !7;
        out.extend_from_slice(&(dw_length as u32).to_le_bytes());
        out.extend_from_slice(&WIN_CERT_REVISION_2_0.to_le_bytes());
        out.extend_from_slice(&WIN_CERT_TYPE_PKCS_SIGNED_DATA.to_le_bytes());
        out.extend_from_slice(&der);
        out.resize(cert_off + cert_size, 0);

        out[sec_dd_off..sec_dd_off + 4].copy_from_slice(&(cert_off as u32).to_le_bytes());
        out[sec_dd_off + 4..sec_dd_off + 8].copy_from_slice(&(cert_size as u32).to_le_bytes());
        // Write a non-zero PE CheckSum simulating signtool.
        out[checksum_off..checksum_off + 4].copy_from_slice(&0x00d4_8c21u32.to_le_bytes());
        out
    }

    fn write_unpacked_asar_with_integrity(
        asar_path: &std::path::Path,
        unpacked_rel: &str,
        unpacked_bytes: &[u8],
        include_integrity: bool,
    ) {
        use crate::parser::{compute_file_integrity, encode_asar_header, unpacked_sidecar_dir};
        if let Some(parent) = asar_path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let pkg = br#"{"name":"claude","version":"19.9903.1"}"#;
        let pkg_integrity = compute_file_integrity(pkg);
        let mut unpacked_leaf = serde_json::Map::new();
        unpacked_leaf.insert(
            "size".into(),
            serde_json::Value::from(unpacked_bytes.len() as u64),
        );
        unpacked_leaf.insert("unpacked".into(), serde_json::Value::Bool(true));
        if include_integrity {
            unpacked_leaf.insert(
                "integrity".into(),
                serde_json::to_value(compute_file_integrity(unpacked_bytes)).unwrap(),
            );
        }
        let parts: Vec<&str> = unpacked_rel.split('/').collect();
        assert_eq!(parts.len(), 2);
        let header = serde_json::json!({
            "files": {
                "package.json": {
                    "size": pkg.len(),
                    "offset": "0",
                    "integrity": pkg_integrity,
                },
                parts[0]: {
                    "files": {
                        parts[1]: unpacked_leaf,
                    }
                }
            }
        });
        let mut out = encode_asar_header(&serde_json::to_string(&header).unwrap());
        out.extend_from_slice(pkg);
        fs::write(asar_path, out).unwrap();
        let disk_unpacked = unpacked_sidecar_dir(asar_path)
            .join(parts[0])
            .join(parts[1]);
        fs::create_dir_all(disk_unpacked.parent().unwrap()).unwrap();
        fs::write(disk_unpacked, unpacked_bytes).unwrap();
    }

    #[test]
    fn unsigned_pe_signed_post_pack_verifies_by_pre_sign_integrity_and_rejects_tampering() {
        let dir = fresh_dir("case1");
        let asar_path = dir.join("app.asar");
        let unsigned_pe = build_unsigned_pe64(4099); // deliberately non-8-byte-aligned pre-sign size!
        write_unpacked_asar_with_integrity(
            &asar_path,
            "native/claude-native-binding.node",
            &unsigned_pe,
            true,
        );

        let unpacked_pe = dir
            .join("app.asar.unpacked")
            .join("native")
            .join("claude-native-binding.node");

        // 1. Replace on-disk binary with post-pack Authenticode-signed version -> MUST PASS!
        let signed_pe = sign_synthetic_pe64(&unsigned_pe, 20_480);
        assert!(signed_pe.len() > unsigned_pe.len());
        fs::write(&unpacked_pe, &signed_pe).unwrap();
        let parsed = parse_asar_file(&asar_path).unwrap();
        assert_eq!(parsed.verify_unpacked_sidecar(&asar_path).unwrap(), 1);

        // 2. Flip 1 byte in PE code section and re-sign -> pre-sign SHA-256 mismatch MUST REJECT!
        let mut tampered_pe = unsigned_pe.clone();
        tampered_pe[0x220] ^= 0xff;
        let signed_tampered = sign_synthetic_pe64(&tampered_pe, 20_480);
        fs::write(&unpacked_pe, &signed_tampered).unwrap();
        assert!(parsed.verify_unpacked_sidecar(&asar_path).is_err());

        // 3. Append arbitrary unsigned bytes after valid cert table -> MUST REJECT!
        let mut trailing_junk = signed_pe.clone();
        trailing_junk.extend_from_slice(b"EXTRA");
        fs::write(&unpacked_pe, &trailing_junk).unwrap();
        assert!(parsed.verify_unpacked_sidecar(&asar_path).is_err());

        // 4. Truncated file (`actual < expected`) -> MUST REJECT!
        fs::write(&unpacked_pe, &unsigned_pe[..unsigned_pe.len() - 16]).unwrap();
        assert!(parsed.verify_unpacked_sidecar(&asar_path).is_err());

        // 5. Without ASAR `integrity` metadata, Case 1 fails closed unless OS Authenticode confirms!
        let no_int_dir = fresh_dir("case1-no-integrity");
        let no_int_asar = no_int_dir.join("app.asar");
        write_unpacked_asar_with_integrity(
            &no_int_asar,
            "native/claude-native-binding.node",
            &unsigned_pe,
            false,
        );
        fs::write(
            no_int_dir
                .join("app.asar.unpacked")
                .join("native")
                .join("claude-native-binding.node"),
            &signed_pe,
        )
        .unwrap();
        let parsed_no_int = parse_asar_file(&no_int_asar).unwrap();
        assert!(parsed_no_int.verify_unpacked_sidecar(&no_int_asar).is_err());
        assert_eq!(
            parsed_no_int
                .verify_unpacked_sidecar_with_verifiers(&no_int_asar, None, Some(&|_| true))
                .unwrap(),
            1
        );

        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&no_int_dir);
    }

    #[test]
    fn dual_signed_pe_requires_os_authenticode_verifier_and_fails_closed_without_it() {
        let dir = fresh_dir("case2");
        let asar_path = dir.join("app.asar");
        let unsigned_pe = build_unsigned_pe64(4096);
        let first_signed = sign_synthetic_pe64(&unsigned_pe, 10_000);
        let dual_signed = sign_synthetic_pe64(&unsigned_pe, 30_800);
        assert!(dual_signed.len() > first_signed.len());

        let mut builder = AsarFixtureBuilder::new();
        builder
            .add_text("package.json", r#"{"name":"claude","version":"19.9903.1"}"#)
            .add_unpacked_file("native/OpenConsole.exe", first_signed);
        builder.write_to_disk(&asar_path).unwrap();

        let unpacked_pe = dir
            .join("app.asar.unpacked")
            .join("native")
            .join("OpenConsole.exe");
        fs::write(&unpacked_pe, &dual_signed).unwrap();

        let parsed = parse_asar_file(&asar_path).unwrap();
        // Without OS Authenticode verifier -> MUST FAIL CLOSED!
        assert!(parsed.verify_unpacked_sidecar(&asar_path).is_err());
        // With OS Authenticode verifier returning false -> MUST FAIL CLOSED!
        assert!(parsed
            .verify_unpacked_sidecar_with_verifiers(&asar_path, None, Some(&|_| false))
            .is_err());
        // With OS Authenticode verifier returning true -> MUST PASS!
        assert_eq!(
            parsed
                .verify_unpacked_sidecar_with_verifiers(&asar_path, None, Some(&|_| true))
                .unwrap(),
            1
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
