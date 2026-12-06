//! Read Electron's named PE resource before considering legacy marker-only images.
use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{BufReader, Cursor, Read, Seek, SeekFrom, Write};
use std::ops::Range;
use std::path::Path;

use object::read::pe::ImageNtHeaders;
use object::read::{ReadCache, ReadRef};
use object::{pe, FileKind, LittleEndian as LE};
use serde::Deserialize;
use serde_json::value::RawValue;

use super::{validate_sha256_hex, AsarError, Result};

fn invalid(e: impl std::fmt::Display) -> AsarError {
    AsarError::InvalidArchive(e.to_string())
}

#[derive(Deserialize)]
struct Record<'a> {
    file: String,
    alg: String,
    #[serde(borrow)]
    value: &'a RawValue,
}

type Slots = BTreeMap<u64, String>;

fn record_slot(
    bytes: &[u8],
    record: Record<'_>,
    base: u64,
    name: &str,
    slots: &mut Slots,
) -> Result<()> {
    if record.file.replace('\\', "/") != format!("resources/{name}") {
        return Ok(());
    }
    if !record.alg.eq_ignore_ascii_case("sha256") {
        return Err(invalid("unsupported embedded digest algorithm"));
    }
    let quoted = record.value.get();
    let value = quoted
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .ok_or_else(|| invalid("invalid embedded digest"))?;
    validate_sha256_hex(value)?;
    let offset = value.as_ptr() as usize - bytes.as_ptr() as usize;
    slots.insert(base + offset as u64, value.to_owned());
    Ok(())
}

// Metadata reads stay within the resource data directory. Resource payload RVAs
// are mapped separately because they need not follow their directory entries.
fn native_resources<'a, R: ReadRef<'a>, Pe: ImageNtHeaders>(
    data: R,
) -> Result<Option<Vec<Range<u64>>>> {
    let dos = pe::ImageDosHeader::parse(data).map_err(invalid)?;
    let mut at = u64::from(dos.nt_headers_offset());
    let (nt, directories) = Pe::parse(data, &mut at).map_err(invalid)?;
    let sections = nt.sections(data, at).map_err(invalid)?;
    let Some(dir) = directories.get(pe::IMAGE_DIRECTORY_ENTRY_RESOURCE) else {
        return Ok(None);
    };
    let (base, size) = dir.file_range(&sections).map_err(invalid)?;
    let relative = |offset: u32, size_needed: u32| -> Result<u64> {
        if offset.checked_add(size_needed).is_none_or(|end| end > size) {
            return Err(invalid("resource metadata outside directory"));
        }
        Ok(u64::from(base) + u64::from(offset))
    };
    let children = |offset: u32, name: Option<&str>| -> Result<Vec<(u32, bool)>> {
        let header = data
            .read_at::<pe::ImageResourceDirectory>(relative(offset, 16)?)
            .map_err(|_| invalid("truncated resource directory"))?;
        let count = u32::from(header.number_of_named_entries.get(LE))
            + u32::from(header.number_of_id_entries.get(LE));
        let entries = data
            .read_slice_at::<pe::ImageResourceDirectoryEntry>(
                relative(offset + 16, count * 8)?,
                count as usize,
            )
            .map_err(|_| invalid("truncated resource directory entries"))?;
        let mut result = Vec::new();
        for entry in entries {
            if let Some(name) = name {
                if !entry.has_name() {
                    continue;
                }
                let offset = entry.name_or_id.get(LE) & 0x7fff_ffff;
                let length = data
                    .read_bytes_at(relative(offset, 2)?, 2)
                    .map_err(|_| invalid("truncated resource name"))?;
                let chars = u16::from_le_bytes([length[0], length[1]]) as u32;
                if chars as usize != name.len() {
                    continue;
                }
                let bytes = data
                    .read_bytes_at(relative(offset + 2, chars * 2)?, u64::from(chars) * 2)
                    .map_err(|_| invalid("invalid resource name"))?;
                if !bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .zip(name.bytes())
                    .all(|(unit, ascii)| unit[1] == 0 && unit[0].eq_ignore_ascii_case(&ascii))
                {
                    continue;
                }
            }
            result.push((entry.data_offset(), entry.is_table()));
        }
        Ok(result)
    };
    let mut ranges = Vec::new();
    for (ty, table) in children(0, Some("Integrity"))? {
        if !table {
            return Err(invalid("invalid Integrity resource type"));
        }
        for (id, table) in children(ty, Some("ElectronAsar"))? {
            if !table {
                return Err(invalid("invalid ElectronAsar resource languages"));
            }
            let languages = children(id, None)?;
            if languages.is_empty() {
                return Err(invalid("ElectronAsar resource has no language entries"));
            }
            for (payload, table) in languages {
                if table {
                    return Err(invalid("invalid ElectronAsar resource leaf"));
                }
                let leaf = data
                    .read_at::<pe::ImageResourceDataEntry>(relative(payload, 16)?)
                    .map_err(|_| invalid("truncated resource leaf"))?;
                let (offset, available) = sections
                    .pe_file_range_at(leaf.offset_to_data.get(LE))
                    .ok_or_else(|| invalid("invalid resource RVA"))?;
                let len = leaf.size.get(LE);
                if len > available {
                    return Err(invalid("resource crosses the file-backed section"));
                }
                ranges.push(u64::from(offset)..u64::from(offset) + u64::from(len));
            }
        }
    }
    // Older packagers can store the compact marker outside the resource tree.
    // A present named resource is authoritative for every requested archive.
    Ok((!ranges.is_empty()).then_some(ranges))
}

// Read one native JSON record at a time. Preserve its exact file offset so a
// successful update changes only the 64 digest bytes, including in pretty JSON.
fn resource_slots<R: Read + Seek>(
    reader: &mut R,
    range: Range<u64>,
    name: &str,
    out: &mut Slots,
) -> Result<()> {
    reader.seek(SeekFrom::Start(range.start))?;
    let mut input = BufReader::new(reader.take(range.end - range.start)).bytes();
    let mut pos = range.start;
    // The linked JSON can contain unknown fields, objects and escaped strings.
    let mut opening = None;
    for byte in input.by_ref() {
        let byte = byte?;
        pos += 1;
        if !byte.is_ascii_whitespace() {
            opening = Some(byte);
            break;
        }
    }
    if opening != Some(b'[') {
        return Err(invalid("expected an ElectronAsar JSON array"));
    }
    let mut start = None;
    let mut record = Vec::new();
    let (mut depth, mut quoted, mut escape) = (0usize, false, false);
    let (mut expect_record, mut closed, mut any) = (true, false, false);
    for byte in input {
        let b = byte?;
        let at = pos;
        pos += 1;
        if depth == 0 {
            if b.is_ascii_whitespace() || (closed && b == 0) {
                continue;
            }
            if closed {
                return Err(invalid("trailing ElectronAsar resource data"));
            }
            if b == b']' && (!expect_record || !any) {
                closed = true;
                continue;
            }
            if b == b',' && !expect_record {
                expect_record = true;
                continue;
            }
            if b != b'{' || !expect_record {
                return Err(invalid("invalid ElectronAsar array member"));
            }
            start = Some(at);
        }
        record.push(b);
        if quoted {
            if escape {
                escape = false
            } else if b == b'\\' {
                escape = true
            } else if b == b'"' {
                quoted = false
            }
        } else if b == b'"' {
            quoted = true
        } else if b == b'{' {
            depth += 1
        } else if b == b'}' {
            depth -= 1;
            if depth == 0 {
                record_slot(
                    &record,
                    serde_json::from_slice(&record)?,
                    start.take().unwrap(),
                    name,
                    out,
                )?;
                record.clear();
                any = true;
                expect_record = false;
            }
        }
    }
    if !closed {
        return Err(invalid("truncated ElectronAsar JSON array"));
    }
    Ok(())
}

fn legacy_slots<R: Read + Seek>(
    reader: &mut R,
    len: u64,
    name: &str,
    slots: &mut Slots,
) -> Result<()> {
    // Legacy images have no named resource. Inspect overlapping windows around
    // compact Electron records without keeping the executable in memory.
    const WINDOW: usize = 64 * 1024;
    let mut buf = vec![0; WINDOW * 2];
    reader.seek(SeekFrom::Start(0))?;
    let mut base = 0;
    let mut carried = 0;
    while base < len {
        let n = (len - base).min(buf.len() as u64) as usize;
        reader.read_exact(&mut buf[carried..n])?;
        let bytes = &buf[..n];
        for file in memchr::memmem::find_iter(bytes, br#""file""#) {
            let Some(start) = memchr::memrchr(b'{', &bytes[..file]) else {
                continue;
            };
            let mut d = serde_json::Deserializer::from_slice(&bytes[start..]);
            match Record::deserialize(&mut d) {
                Ok(record) => record_slot(bytes, record, base, name, slots)?,
                Err(error) => {
                    // A record cut by the window is parsed on the next iteration.
                    if error.is_eof() && base + (n as u64) < len && start >= WINDOW {
                        continue;
                    }
                    let candidate = &bytes[start..];
                    let end = memchr::memchr(b'}', candidate).unwrap_or(candidate.len());
                    let record = &candidate[..end];
                    let tail = &bytes[file + 6..];
                    let tail = tail
                        .iter()
                        .position(|b| !b.is_ascii_whitespace())
                        .and_then(|n| tail[n..].strip_prefix(b":"));
                    let target = tail
                        .and_then(|value| {
                            String::deserialize(&mut serde_json::Deserializer::from_slice(value))
                                .ok()
                        })
                        .is_some_and(|file| file.replace('\\', "/") == format!("resources/{name}"));
                    if target && memchr::memmem::find(record, br#""alg""#).is_some() {
                        return Err(invalid(format!(
                            "malformed legacy integrity record for {name}"
                        )));
                    }
                }
            }
        }
        if n < buf.len() {
            break;
        }
        buf.copy_within(WINDOW.., 0);
        carried = WINDOW;
        base += WINDOW as u64;
    }
    Ok(())
}

fn locate<R: Read + Seek>(reader: &mut R, name: &str) -> Result<Slots> {
    let len = reader.seek(SeekFrom::End(0))?;
    let cache = ReadCache::new(&mut *reader);
    let ranges = match FileKind::parse(&cache) {
        Ok(FileKind::Pe32) => native_resources::<_, pe::ImageNtHeaders32>(&cache)?,
        Ok(FileKind::Pe64) => native_resources::<_, pe::ImageNtHeaders64>(&cache)?,
        _ => {
            if let Ok(dos) = pe::ImageDosHeader::parse(&cache) {
                let at = u64::from(dos.nt_headers_offset());
                if cache.read_bytes_at(at, 4).ok() == Some(b"PE\0\0") {
                    return Err(invalid("unsupported or truncated PE optional header"));
                }
            }
            None
        }
    };
    drop(cache);
    let mut slots = Slots::new();
    if let Some(ranges) = ranges {
        for range in ranges {
            resource_slots(reader, range, name, &mut slots)?;
        }
    } else {
        legacy_slots(reader, len, name, &mut slots)?;
    }
    let first = slots
        .values()
        .next()
        .ok_or_else(|| AsarError::IntegrityMarkerNotFound(name.into()))?;
    if !slots.values().all(|v| v.eq_ignore_ascii_case(first)) {
        return Err(invalid(format!("inconsistent ASAR hashes for {name}")));
    }
    Ok(slots)
}

fn read_hash<R: Read + Seek>(mut reader: R, name: &str) -> Result<String> {
    Ok(locate(&mut reader, name)?
        .into_values()
        .next()
        .unwrap()
        .to_ascii_lowercase())
}

fn write_hash<R: Read + Seek + Write>(mut reader: R, name: &str, hash: &str) -> Result<bool> {
    validate_sha256_hex(hash)?;
    let hash = hash.to_ascii_lowercase();
    let mut changed = false;
    for (at, old) in locate(&mut reader, name)? {
        if old != hash {
            reader.seek(SeekFrom::Start(at))?;
            reader.write_all(hash.as_bytes())?;
            changed = true;
        }
    }
    Ok(changed)
}

pub fn read_embedded_asar_hash_file(path: &Path, name: &str) -> Result<String> {
    read_hash(File::open(path)?, name)
}
pub fn read_embedded_asar_hash_bytes(bytes: &[u8], name: &str) -> Result<String> {
    read_hash(Cursor::new(bytes), name)
}
pub fn sync_embedded_asar_hash_file(path: &Path, name: &str, hash: &str) -> Result<bool> {
    let mut file = OpenOptions::new().read(true).write(true).open(path)?;
    let changed = write_hash(&mut file, name, hash)?;
    if changed {
        file.sync_all()?;
    }
    Ok(changed)
}
pub fn sync_embedded_asar_hash_bytes(bytes: &mut [u8], name: &str, hash: &str) -> Result<bool> {
    write_hash(Cursor::new(bytes), name, hash)
}
