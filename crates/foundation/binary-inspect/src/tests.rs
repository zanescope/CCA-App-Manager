use super::*;
use std::io::Cursor;

fn pe(machine: u16, chpe: bool) -> Vec<u8> {
    let mut data = vec![0; 0x600];
    data[..2].copy_from_slice(b"MZ");
    data[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    data[0x80..0x84].copy_from_slice(b"PE\0\0");
    data[0x84..0x86].copy_from_slice(&machine.to_le_bytes());
    data[0x86..0x88].copy_from_slice(&1u16.to_le_bytes());
    data[0x94..0x96].copy_from_slice(&240u16.to_le_bytes());
    let opt = &mut data[0x98..];
    opt[..2].copy_from_slice(&0x20bu16.to_le_bytes());
    opt[60..64].copy_from_slice(&0x200u32.to_le_bytes());
    opt[108..112].copy_from_slice(&16u32.to_le_bytes());
    opt[192..196].copy_from_slice(&0x1080u32.to_le_bytes());
    opt[196..200].copy_from_slice(&0x100u32.to_le_bytes());
    let section = &mut opt[240..];
    section[8..12].copy_from_slice(&0x400u32.to_le_bytes());
    section[12..16].copy_from_slice(&0x1000u32.to_le_bytes());
    section[16..20].copy_from_slice(&0x400u32.to_le_bytes());
    section[20..24].copy_from_slice(&0x200u32.to_le_bytes());
    data[0x280..0x284].copy_from_slice(&0x100u32.to_le_bytes());
    if chpe {
        data[0x348..0x350].copy_from_slice(&0x140001300u64.to_le_bytes());
    }
    data
}

#[test]
fn load_config_distinguishes_hybrid_images_and_rejects_unprovable_layouts() {
    for (machine, hybrid, expected) in [
        (0x8664, false, PeAbi::X64),
        (0xaa64, false, PeAbi::Arm64),
        (0x8664, true, PeAbi::Arm64Ec),
        (0xaa64, true, PeAbi::Arm64X),
        (0xa641, false, PeAbi::Arm64Ec),
        (0xa64e, false, PeAbi::Arm64X),
    ] {
        let bytes = pe(machine, hybrid);
        assert_eq!(pe_abi(&mut Cursor::new(&bytes)).unwrap(), expected);
        assert!(verify_addon(&mut Cursor::new(&bytes), &bytes).is_ok());
        assert!(verify_addon(
            &mut Cursor::new(&bytes),
            &pe(if machine == 0x8664 { 0xaa64 } else { 0x8664 }, false)
        )
        .is_err());
    }
    let mut bad = pe(0x8664, true);
    bad[0x158..0x15c].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(pe_abi(&mut Cursor::new(bad)).is_err());
    assert!(pe_abi(&mut Cursor::new(&pe(0x8664, true)[..0x34c])).is_err());
    assert!(pe_abi(&mut Cursor::new(pe(0x14c, false))).is_err());
}

#[test]
fn fuses_span_chunks_and_all_slices_must_agree() {
    let mut data = vec![0u8; 65531];
    assert_eq!(embedded_integrity(&mut Cursor::new(&data)).unwrap(), None);
    let wire = b"dL7pKGdnNz796PbbjQWNKmHXBZaB9tsX\x01\x08";
    data.extend_from_slice(wire);
    assert!(embedded_integrity(&mut Cursor::new(&data)).is_err());
    data.extend_from_slice(b"110r1010");
    assert_eq!(
        embedded_integrity(&mut Cursor::new(&data)).unwrap(),
        Some(true)
    );
    data.extend_from_slice(wire);
    data.extend_from_slice(b"110r0010");
    assert!(embedded_integrity(&mut Cursor::new(&data)).is_err());
    for tail in [b"\x02\x0511101", b"\x01\x051110r", b"\x01\x051110?"] {
        let data = [&wire[..32], tail.as_slice()].concat();
        assert!(embedded_integrity(&mut Cursor::new(data)).is_err());
    }
}
