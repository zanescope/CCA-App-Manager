//! Electron's macOS digest slot is stored in __DATA_CONST,__asar_integrity.
//! Walk only architecture headers, load commands and the declared sections.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::fs::{File, OpenOptions};
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::mem::size_of;
use std::ops::Range;
use std::path::Path;

use memchr::memmem;
use object::macho;
use object::read::macho::{MachHeader, Section, Segment};
use object::{Endian, Endianness, Pod};

use super::{
    ELECTRON_37_MACOS_SENTINEL, ELECTRON_MACOS_DIGEST_SLOT_LEN, SLOT_OFFSET_DIGEST_END,
    SLOT_OFFSET_DIGEST_START, SLOT_OFFSET_USED, SLOT_OFFSET_VERSION, SUPPORTED_DIGEST_SLOT_VERSION,
};
use crate::parser::{AsarError, Result};

fn invalid() -> AsarError {
    AsarError::InvalidArchive("invalid Mach-O framework layout or integrity section".into())
}

fn subrange(parent: &Range<u64>, offset: u64, size: u64) -> Result<Range<u64>> {
    let start = parent.start.checked_add(offset).ok_or_else(invalid)?;
    let end = start
        .checked_add(size)
        .filter(|end| *end <= parent.end)
        .ok_or_else(invalid)?;
    Ok(start..end)
}

fn read_at(reader: &mut (impl Read + Seek), position: u64, buf: &mut [u8]) -> Result<()> {
    reader.seek(SeekFrom::Start(position))?;
    reader.read_exact(buf)?;
    Ok(())
}

fn record<T: Pod>(reader: &mut (impl Read + Seek), area: &Range<u64>) -> Result<T> {
    // All callers read fixed Mach-O metadata up to a section_64; no load-command
    // length, symbol-table length or section size controls this allocation.
    #[repr(align(8))]
    struct Aligned([u8; size_of::<macho::Section64<Endianness>>()]);
    let mut storage = Aligned([0; size_of::<macho::Section64<Endianness>>()]);
    let size = size_of::<T>();
    subrange(area, 0, size as u64)?;
    let bytes = storage.0.get_mut(..size).ok_or_else(invalid)?;
    read_at(reader, area.start, bytes)?;
    Ok(*object::pod::from_bytes::<T>(bytes)
        .map_err(|_| invalid())?
        .0)
}

fn thin_sections<M: MachHeader<Endian = Endianness>>(
    reader: &mut (impl Read + Seek),
    image: Range<u64>,
    sections: &mut Vec<Range<u64>>,
) -> Result<()> {
    let header: M = record(reader, &image)?;
    let endian = header.endian().map_err(|_| invalid())?;
    let mut commands = subrange(
        &image,
        size_of::<M>() as u64,
        header.sizeofcmds(endian) as u64,
    )?;
    let segment_command = if header.is_type_64() {
        macho::LC_SEGMENT_64
    } else {
        macho::LC_SEGMENT
    };
    for _ in 0..header.ncmds(endian) {
        let command: macho::LoadCommand<Endianness> = record(reader, &commands)?;
        let size = command.cmdsize.get(endian) as u64;
        if size < size_of::<macho::LoadCommand<Endianness>>() as u64 {
            return Err(invalid());
        }
        let area = subrange(&commands, 0, size)?;
        commands.start = area.end;
        if command.cmd.get(endian) != segment_command {
            continue;
        }
        let segment: M::Segment = record(reader, &area)?;
        let (offset, size) = segment.file_range(endian);
        let segment_file = subrange(&image, offset, size)?;
        if segment.name() != b"__DATA_CONST" {
            continue;
        }
        let section_size = size_of::<M::Section>() as u64;
        let mut table = subrange(
            &area,
            size_of::<M::Segment>() as u64,
            u64::from(segment.nsects(endian)) * section_size,
        )?;
        while table.start < table.end {
            let section: M::Section = record(reader, &table)?;
            table.start += section_size;
            if section.name() != b"__asar_integrity" {
                continue;
            }
            if section.segment_name() != segment.name() {
                return Err(invalid());
            }
            let (offset, size) = section.file_range(endian).ok_or_else(invalid)?;
            let bytes = subrange(&image, offset, size)?;
            if bytes.start < segment_file.start
                || bytes.end > segment_file.end
                || bytes.start < commands.end
            {
                return Err(invalid());
            }
            sections.push(bytes);
        }
    }
    if commands.start != commands.end {
        return Err(invalid());
    }
    Ok(())
}

fn magic(reader: &mut (impl Read + Seek), image: &Range<u64>) -> Result<u32> {
    let bytes = record::<[u8; 4]>(reader, image)?;
    Ok(u32::from_be_bytes(bytes))
}

fn thin(
    reader: &mut (impl Read + Seek),
    image: Range<u64>,
    sections: &mut Vec<Range<u64>>,
) -> Result<()> {
    match magic(reader, &image)? {
        macho::MH_MAGIC | macho::MH_CIGAM => {
            thin_sections::<macho::MachHeader32<Endianness>>(reader, image, sections)
        }
        macho::MH_MAGIC_64 | macho::MH_CIGAM_64 => {
            thin_sections::<macho::MachHeader64<Endianness>>(reader, image, sections)
        }
        _ => Err(invalid()),
    }
}

fn check_disjoint(regions: &mut [Range<u64>]) -> Result<()> {
    regions.sort_unstable_by_key(|r| r.start);
    if regions.windows(2).any(|w| w[0].end > w[1].start) {
        return Err(invalid());
    }
    Ok(())
}

fn sections(reader: &mut (impl Read + Seek), len: u64) -> Result<(Vec<Range<u64>>, bool)> {
    let image = 0..len;
    if len < 4 {
        return Ok((vec![], false));
    }
    let format = magic(reader, &image)?;
    let mut sections = Vec::new();
    match format {
        macho::MH_MAGIC | macho::MH_CIGAM | macho::MH_MAGIC_64 | macho::MH_CIGAM_64 => {
            thin(reader, image, &mut sections)?
        }
        macho::FAT_MAGIC | macho::FAT_MAGIC_64 | macho::FAT_CIGAM | macho::FAT_CIGAM_64 => {
            let endian = if matches!(format, macho::FAT_MAGIC | macho::FAT_MAGIC_64) {
                Endianness::Big
            } else {
                Endianness::Little
            };
            let wide = matches!(format, macho::FAT_MAGIC_64 | macho::FAT_CIGAM_64);
            let arch_size = if wide {
                size_of::<macho::FatArch64>()
            } else {
                size_of::<macho::FatArch32>()
            };
            let count = endian.read_u32_bytes(record(reader, &(4..len))?);
            let table = subrange(&image, 8, u64::from(count) * arch_size as u64)?;
            let mut slices = Vec::new();
            for i in 0..count {
                let pos = table.start + u64::from(i) * arch_size as u64 + 8;
                let (offset, size) = if wide {
                    (
                        endian.read_u64_bytes(record(reader, &(pos..table.end))?),
                        endian.read_u64_bytes(record(reader, &(pos + 8..table.end))?),
                    )
                } else {
                    (
                        u64::from(endian.read_u32_bytes(record(reader, &(pos..table.end))?)),
                        u64::from(endian.read_u32_bytes(record(reader, &(pos + 4..table.end))?)),
                    )
                };
                let slice = subrange(&image, offset, size)?;
                if slice.start < table.end || size < 4 {
                    return Err(invalid());
                }
                slices.push(slice);
            }
            check_disjoint(&mut slices)?;
            for slice in slices {
                thin(reader, slice, &mut sections)?;
            }
        }
        // The original byte API also accepts raw slot streams without a Mach-O
        // container. Once a Mach-O magic is present, malformed images fail closed.
        _ => return Ok((vec![image], false)),
    }
    check_disjoint(&mut sections)?;
    Ok((sections, true))
}

#[derive(Default)]
struct Slots {
    found: bool,
    active: Vec<(u64, [u8; 32])>,
}

fn inspect(reader: &mut (impl Read + Seek)) -> Result<Slots> {
    let len = reader.seek(SeekFrom::End(0))?;
    let (sections, structured) = sections(reader, len)?;
    let mut slots = Slots::default();
    const CHUNK: usize = 64 * 1024;
    let mut buf = vec![0; CHUNK + ELECTRON_MACOS_DIGEST_SLOT_LEN - 1];
    let finder = memmem::Finder::new(ELECTRON_37_MACOS_SENTINEL.as_bytes());
    for section in sections {
        let mut start = section.start;
        let mut found = false;
        while start < section.end {
            let n = (section.end - start).min(buf.len() as u64) as usize;
            read_at(reader, start, &mut buf[..n])?;
            let step = CHUNK.min(n);
            let mut cursor = 0;
            while cursor < step {
                let Some(i) = finder.find(&buf[cursor..n]) else {
                    break;
                };
                let at = cursor + i;
                if at >= step {
                    break;
                }
                let slot = buf[..n]
                    .get(at..at + ELECTRON_MACOS_DIGEST_SLOT_LEN)
                    .ok_or_else(invalid)?;
                found = true;
                match slot[SLOT_OFFSET_USED] {
                    0 => (),
                    1 if slot[SLOT_OFFSET_VERSION] == SUPPORTED_DIGEST_SLOT_VERSION => {
                        let digest = slot[SLOT_OFFSET_DIGEST_START..SLOT_OFFSET_DIGEST_END]
                            .try_into()
                            .map_err(|_| invalid())?;
                        slots
                            .active
                            .push((start + (at + SLOT_OFFSET_DIGEST_START) as u64, digest));
                    }
                    _ => return Err(invalid()),
                }
                cursor = at + ELECTRON_MACOS_DIGEST_SLOT_LEN;
            }
            start += cursor.max(step) as u64;
        }
        if structured && !found {
            return Err(invalid());
        }
        slots.found |= found;
    }
    Ok(slots)
}

fn active(slots: Slots) -> Option<Vec<[u8; 32]>> {
    (!slots.active.is_empty()).then(|| slots.active.into_iter().map(|(_, digest)| digest).collect())
}

pub fn read_electron_framework_active_digests(bytes: &[u8]) -> Result<Option<Vec<[u8; 32]>>> {
    Ok(active(inspect(&mut Cursor::new(bytes))?))
}

pub fn read_framework_digests_file(path: &Path) -> Result<Option<Vec<[u8; 32]>>> {
    Ok(active(inspect(&mut File::open(path)?)?))
}

fn update(file: &mut (impl Read + Write + Seek), digest: &[u8; 32]) -> Result<usize> {
    let slots = inspect(file)?;
    if !slots.found {
        return Err(AsarError::IntegrityMarkerNotFound(
            "Electron Framework IntegrityDictionaryDigestSlot sentinel".into(),
        ));
    }
    let mut changed = 0;
    for (offset, previous) in slots.active {
        if previous != *digest {
            file.seek(SeekFrom::Start(offset))?;
            file.write_all(digest)?;
            changed += 1;
        }
    }
    Ok(changed)
}

pub fn sync_electron_framework_digest_slots(bytes: &mut [u8], digest: &[u8; 32]) -> Result<usize> {
    update(&mut Cursor::new(bytes), digest)
}

/// Update a staged Framework. All architecture slices are validated before the
/// first write; a successful return flushes the changed digest slots to disk.
pub fn sync_framework_slots_file(path: &Path, digest: &[u8; 32]) -> Result<usize> {
    let mut file = OpenOptions::new().read(true).write(true).open(path)?;
    let changed = update(&mut file, digest)?;
    if changed != 0 {
        file.sync_all()?;
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot(version: u8, digest: u8) -> Vec<u8> {
        let mut bytes = ELECTRON_37_MACOS_SENTINEL.as_bytes().to_vec();
        bytes.extend([1, version]);
        bytes.extend([digest; 32]);
        bytes
    }

    fn thin_fixture(wide: bool, data: &[u8], declared_size: usize) -> (Vec<u8>, usize) {
        let (header, segment, section) = if wide { (32, 72, 80) } else { (28, 56, 68) };
        let start = 384usize;
        let mut bytes = vec![0; start];
        let magic = if wide {
            macho::MH_MAGIC_64
        } else {
            macho::MH_MAGIC
        };
        bytes[..4].copy_from_slice(&magic.to_le_bytes());
        bytes[12..16].copy_from_slice(&macho::MH_DYLIB.to_le_bytes());
        bytes[16..20].copy_from_slice(&1u32.to_le_bytes());
        bytes[20..24].copy_from_slice(&((segment + section) as u32).to_le_bytes());
        let cmd = if wide {
            macho::LC_SEGMENT_64
        } else {
            macho::LC_SEGMENT
        };
        let seg = &mut bytes[header..header + segment];
        seg[..4].copy_from_slice(&cmd.to_le_bytes());
        seg[4..8].copy_from_slice(&((segment + section) as u32).to_le_bytes());
        seg[8..20].copy_from_slice(b"__DATA_CONST");
        if wide {
            seg[40..48].copy_from_slice(&(start as u64).to_le_bytes());
            seg[48..56].copy_from_slice(&(data.len() as u64).to_le_bytes());
            seg[64..68].copy_from_slice(&1u32.to_le_bytes());
        } else {
            seg[32..36].copy_from_slice(&(start as u32).to_le_bytes());
            seg[36..40].copy_from_slice(&(data.len() as u32).to_le_bytes());
            seg[48..52].copy_from_slice(&1u32.to_le_bytes());
        }
        let sec = &mut bytes[header + segment..header + segment + section];
        sec[..16].copy_from_slice(b"__asar_integrity");
        sec[16..28].copy_from_slice(b"__DATA_CONST");
        if wide {
            sec[40..48].copy_from_slice(&(declared_size as u64).to_le_bytes());
            sec[48..52].copy_from_slice(&(start as u32).to_le_bytes());
        } else {
            sec[36..40].copy_from_slice(&(declared_size as u32).to_le_bytes());
            sec[40..44].copy_from_slice(&(start as u32).to_le_bytes());
        }
        // An unrelated marker in the padding is never an Electron slot.
        bytes[240..306].copy_from_slice(&slot(2, 0x44));
        bytes.extend_from_slice(data);
        (bytes, start)
    }

    fn fat_fixture(wide: bool, slices: &[Vec<u8>]) -> Vec<u8> {
        let arch = if wide { 32 } else { 20 };
        let mut image = vec![0; 8 + slices.len() * arch];
        let magic = if wide {
            macho::FAT_MAGIC_64
        } else {
            macho::FAT_MAGIC
        };
        image[..4].copy_from_slice(&magic.to_be_bytes());
        image[4..8].copy_from_slice(&(slices.len() as u32).to_be_bytes());
        for (i, slice) in slices.iter().enumerate() {
            let start = 8 + i * arch;
            let offset = image.len();
            if wide {
                image[start + 8..start + 16].copy_from_slice(&(offset as u64).to_be_bytes());
                image[start + 16..start + 24].copy_from_slice(&(slice.len() as u64).to_be_bytes());
            } else {
                image[start + 8..start + 12].copy_from_slice(&(offset as u32).to_be_bytes());
                image[start + 12..start + 16].copy_from_slice(&(slice.len() as u32).to_be_bytes());
            }
            image.extend_from_slice(slice);
        }
        image
    }

    #[test]
    fn thin_and_universal_frameworks_patch_only_the_declared_sections() {
        let mut body = vec![0; 64 * 1024 - 12];
        body.extend(slot(1, 0x11));
        let (thin32, offset) = thin_fixture(false, &body, body.len());
        let (thin64, _) = thin_fixture(true, &slot(1, 0x22), 66);
        let mut expected = thin32.clone();
        expected[offset + body.len() - 32..].fill(0xbb);
        let mut actual = thin32.clone();
        assert_eq!(
            sync_electron_framework_digest_slots(&mut actual, &[0xbb; 32]).unwrap(),
            1
        );
        assert_eq!(actual, expected);
        for wide in [false, true] {
            let mut universal = fat_fixture(wide, &[thin32.clone(), thin64.clone()]);
            assert_eq!(
                read_electron_framework_active_digests(&universal).unwrap(),
                Some(vec![[0x11; 32], [0x22; 32]])
            );
            let path = std::env::temp_dir().join(format!(
                "cca-framework-sections-{}-{wide}",
                std::process::id()
            ));
            std::fs::write(&path, &universal).unwrap();
            assert_eq!(sync_framework_slots_file(&path, &[0xbb; 32]).unwrap(), 2);
            assert_eq!(sync_framework_slots_file(&path, &[0xbb; 32]).unwrap(), 0);
            assert_eq!(
                read_framework_digests_file(&path).unwrap(),
                Some(vec![[0xbb; 32]; 2])
            );
            assert_eq!(
                sync_electron_framework_digest_slots(&mut universal, &[0xbb; 32]).unwrap(),
                2
            );
            assert_eq!(std::fs::read(&path).unwrap(), universal);
            std::fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn invalid_section_in_last_slice_leaves_the_whole_image_untouched() {
        let good = thin_fixture(true, &slot(1, 1), 66).0;
        for (body, declared) in [(slot(2, 2), 66), (slot(1, 2), 40), (slot(1, 2), 67)] {
            let bad = thin_fixture(false, &body, declared).0;
            let mut bytes = fat_fixture(false, &[good.clone(), bad]);
            let original = bytes.clone();
            assert!(read_electron_framework_active_digests(&bytes).is_err());
            assert!(sync_electron_framework_digest_slots(&mut bytes, &[3; 32]).is_err());
            assert_eq!(bytes, original);
        }
    }
}
