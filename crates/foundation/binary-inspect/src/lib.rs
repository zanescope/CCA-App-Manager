//! Bounded, read-only inspection. Never load a client or its plugin.
pub mod client_version;

use std::io::{self, Cursor, Read, Seek, SeekFrom};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeAbi {
    X64,
    Arm64,
    Arm64Ec,
    Arm64X,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Image {
    Windows(PeAbi),
    LinuxX64,
    LinuxArm64,
    MacX64,
    MacArm64,
    MacUniversal,
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "unrecognized or inconsistent executable metadata",
    )
}

fn at<const N: usize>(r: &mut (impl Read + Seek), offset: u64) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    r.seek(SeekFrom::Start(offset))?;
    r.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn word(data: &[u8], index: usize) -> io::Result<u32> {
    Ok(u32::from_le_bytes(
        data.get(index..index + 4)
            .ok_or_else(invalid)?
            .try_into()
            .map_err(|_| invalid())?,
    ))
}

fn coff(r: &mut (impl Read + Seek)) -> io::Result<(u64, PeAbi)> {
    let dos = at::<64>(r, 0)?;
    let offset = u64::from(word(&dos, 60)?);
    if &dos[..2] != b"MZ" || offset < 64 {
        return Err(invalid());
    }
    let header = at::<6>(r, offset)?;
    if &header[..4] != b"PE\0\0" {
        return Err(invalid());
    }
    let abi = match u16::from_le_bytes([header[4], header[5]]) {
        0x8664 => PeAbi::X64,
        0xaa64 => PeAbi::Arm64,
        0xa641 => PeAbi::Arm64Ec,
        0xa64e => PeAbi::Arm64X,
        _ => return Err(invalid()),
    };
    Ok((offset, abi))
}

/// Translate only fully backed RVAs. A virtual zero-filled tail or two
/// overlapping section claims cannot prove a load configuration.
fn section_offset(
    r: &mut (impl Read + Seek),
    table: u64,
    count: u16,
    rva: u32,
    size: u32,
) -> io::Result<u64> {
    let end = rva.checked_add(size).ok_or_else(invalid)?;
    let len = r.seek(SeekFrom::End(0))?;
    let mut found = None;
    for i in 0..count {
        let entry = at::<40>(r, table + u64::from(i) * 40)?;
        let start = word(&entry, 12)?;
        let Some(delta) = rva.checked_sub(start) else {
            continue;
        };
        let raw_len = word(&entry, 16)?;
        let virtual_len = word(&entry, 8)?;
        if delta >= virtual_len.max(raw_len) {
            continue;
        }
        let file = u64::from(word(&entry, 20)?) + u64::from(delta);
        if end - start > raw_len || file + u64::from(size) > len || found.replace(file).is_some() {
            return Err(invalid());
        }
    }
    found.ok_or_else(invalid)
}

/// Strict PE32+ identity for code that is about to run in the host process.
/// Hybrid executables can advertise an ordinary AMD64 or ARM64 COFF machine.
pub fn pe_abi(r: &mut (impl Read + Seek)) -> io::Result<PeAbi> {
    let (offset, base) = coff(r)?;
    let count = u16::from_le_bytes(at(r, offset + 6)?);
    let optional = u16::from_le_bytes(at(r, offset + 20)?);
    if !(1..=96).contains(&count) || !(112..=4096).contains(&optional) {
        return Err(invalid());
    }
    let opt = offset + 24;
    let table = opt + u64::from(optional);
    let hdr = at::<112>(r, opt)?;
    let headers = u64::from(word(&hdr, 60)?);
    let directory_count = word(&hdr, 108)?;
    if hdr[..2] != [0x0b, 0x02]
        || headers < table + 40 * u64::from(count)
        || headers > r.seek(SeekFrom::End(0))?
        || directory_count > u32::from((optional - 112) / 8)
    {
        return Err(invalid());
    }
    if directory_count <= 10 {
        return Ok(base);
    }
    // IMAGE_DIRECTORY_ENTRY_LOAD_CONFIG = 10.
    let directory = at::<8>(r, opt + 112 + 10 * 8)?;
    let (rva, size) = (word(&directory, 0)?, word(&directory, 4)?);
    if rva == 0 && size == 0 {
        return Ok(base);
    }
    if u64::from(rva) < headers || size < 4 {
        return Err(invalid());
    }
    let config = section_offset(r, table, count, rva, size)?;
    let declared = u32::from_le_bytes(at(r, config)?);
    if declared < 4 || declared > size {
        return Err(invalid());
    }
    // IMAGE_LOAD_CONFIG_DIRECTORY64.CHPEMetadataPointer is at 0xc8.
    if declared <= 0xc8 {
        return Ok(base);
    }
    if declared < 0xd0 {
        return Err(invalid());
    }
    if u64::from_le_bytes(at(r, config + 0xc8)?) == 0 {
        return Ok(base);
    }
    Ok(match base {
        PeAbi::X64 | PeAbi::Arm64Ec => PeAbi::Arm64Ec,
        PeAbi::Arm64 | PeAbi::Arm64X => PeAbi::Arm64X,
    })
}

pub fn verify_addon(host: &mut (impl Read + Seek), module: &[u8]) -> io::Result<PeAbi> {
    let abi = pe_abi(host)?;
    if pe_abi(&mut Cursor::new(module))? != abi {
        return Err(invalid());
    }
    Ok(abi)
}

fn thin_mach(magic: [u8; 8]) -> io::Result<Image> {
    match &magic {
        b"\xcf\xfa\xed\xfe\x0c\0\0\x01" | b"\xfe\xed\xfa\xcf\x01\0\0\x0c" => Ok(Image::MacArm64),
        b"\xcf\xfa\xed\xfe\x07\0\0\x01" | b"\xfe\xed\xfa\xcf\x01\0\0\x07" => Ok(Image::MacX64),
        _ => Err(invalid()),
    }
}

fn fat_mach(r: &mut (impl Read + Seek), head: &[u8; 20]) -> io::Result<Image> {
    let little = head[0] != 0xca;
    let wide = head[if little { 0 } else { 3 }] == 0xbf;
    let number = |bytes: &[u8]| -> u64 {
        let mut x = [0; 8];
        if little {
            x[..bytes.len()].copy_from_slice(bytes);
            u64::from_le_bytes(x)
        } else {
            x[8 - bytes.len()..].copy_from_slice(bytes);
            u64::from_be_bytes(x)
        }
    };
    let count = number(&head[4..8]);
    if !(1..=32).contains(&count) {
        return Err(invalid());
    }
    let stride = if wide { 32 } else { 20 };
    let width = if wide { 8 } else { 4 };
    let len = r.seek(SeekFrom::End(0))?;
    let mut ranges = Vec::new();
    let (mut x64, mut arm64) = (false, false);
    for i in 0..count {
        let mut entry = [0; 32];
        r.seek(SeekFrom::Start(8 + i * stride))?;
        r.read_exact(&mut entry[..stride as usize])?;
        let offset = number(&entry[8..8 + width]);
        let size = number(&entry[8 + width..8 + width * 2]);
        let end = offset.checked_add(size).ok_or_else(invalid)?;
        if offset < 8 + count * stride
            || size < 32
            || end > len
            || ranges
                .iter()
                .any(|&(start, stop)| offset < stop && start < end)
        {
            return Err(invalid());
        }
        ranges.push((offset, end));
        match (number(&entry[..4]), thin_mach(at(r, offset)?)?) {
            (0x0100_0007, Image::MacX64) => x64 = true,
            (0x0100_000c, Image::MacArm64) => arm64 = true,
            _ => return Err(invalid()),
        }
    }
    match (x64, arm64) {
        (true, true) => Ok(Image::MacUniversal),
        (true, false) => Ok(Image::MacX64),
        (false, true) => Ok(Image::MacArm64),
        _ => Err(invalid()),
    }
}

/// Runtime package selection needs the instruction set only. Unlike
/// in-process add-ons, it supports older COFF-only launcher probes.
pub fn runtime_image(r: &mut (impl Read + Seek)) -> io::Result<Image> {
    let h = at::<20>(r, 0)?;
    match &h[..4] {
        b"\x7fELF" if h[4..6] == [2, 1] => match u16::from_le_bytes([h[18], h[19]]) {
            62 => Ok(Image::LinuxX64),
            183 => Ok(Image::LinuxArm64),
            _ => Err(invalid()),
        },
        b"\xca\xfe\xba\xbe" | b"\xca\xfe\xba\xbf" | b"\xbe\xba\xfe\xca" | b"\xbf\xba\xfe\xca" => {
            fat_mach(r, &h)
        }
        _ if h.starts_with(b"MZ") => {
            let (offset, abi) = coff(r)?;
            let opt_len = u16::from_le_bytes(at(r, offset + 20)?);
            Ok(Image::Windows(if opt_len == 0 { abi } else { pe_abi(r)? }))
        }
        _ => thin_mach(h[..8].try_into().map_err(|_| invalid())?),
    }
}

/// Stream all Electron V1 wires. The 32-byte sentinel may span a buffer
/// boundary. Multiple slices must agree and have a readable integrity bit.
pub fn embedded_integrity(r: &mut (impl Read + Seek)) -> io::Result<Option<bool>> {
    const TAG: &[u8] = b"dL7pKGdnNz796PbbjQWNKmHXBZaB9tsX";
    let finder = memchr::memmem::Finder::new(TAG);
    let mut buffer = vec![0; 65536 + TAG.len() - 1];
    let mut carry = 0;
    let mut status = None;
    let mut pos = 0;
    let mut hits = 0;
    r.rewind()?;
    loop {
        let n = r.read(&mut buffer[carry..])?;
        if n == 0 {
            return Ok(status);
        }
        let end = carry + n;
        for index in finder.find_iter(&buffer[..end]) {
            hits += 1;
            if hits > 32 {
                return Err(invalid());
            }
            let after = pos + (index + TAG.len() - carry) as u64;
            let [version, len] = at::<2>(r, after)?;
            if version != 1 || len <= 4 {
                return Err(invalid());
            }
            let mut wire = [0; 255];
            r.read_exact(&mut wire[..usize::from(len)])?;
            // Removed (0x72) has no readable on/off value. Inherit (0x90)
            // instructs the writer to keep the original bit and is not a
            // disabled state on disk. Never infer "off" from either.
            let flag = match wire[4] {
                b'0' => false,
                b'1' => true,
                _ => return Err(invalid()),
            };
            if status.replace(flag).is_some_and(|prior| prior != flag) {
                return Err(invalid());
            }
            r.seek(SeekFrom::Start(pos + n as u64))?;
        }
        carry = end.min(TAG.len() - 1);
        buffer.copy_within(end - carry..end, 0);
        pos += n as u64;
    }
}
#[cfg(test)]
mod tests;
