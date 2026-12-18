//! SHA-256 helpers owned directly by `tx-engine` so generic transactions stay independent of ASAR.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;

use ring::digest::{self, Context, SHA256};

// Keep streamed and single-buffer hashes identical, including the lower-case
// hex spelling used by journals, ASAR headers and transaction preconditions.
fn encode(hash: digest::Digest) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(64);
    for &byte in hash.as_ref() {
        text.push(HEX[usize::from(byte >> 4)] as char);
        text.push(HEX[usize::from(byte & 15)] as char);
    }
    text
}

pub struct Sha256Hasher(Context);

impl Default for Sha256Hasher {
    fn default() -> Self {
        Self(Context::new(&SHA256))
    }
}

impl Sha256Hasher {
    pub fn update(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    pub fn finish(self) -> String {
        encode(self.0.finish())
    }

    pub fn finish_bytes(self) -> [u8; 32] {
        self.0
            .finish()
            .as_ref()
            .try_into()
            .expect("SHA-256 is 32 bytes")
    }
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    encode(digest::digest(&SHA256, bytes))
}

/// Check the exact hex representation, in either case. Accepting whitespace
/// or normalizing a user-supplied digest is up to the caller.
pub fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

/// One bounded buffer feeds both the durable copy and the digest of exactly those bytes.
pub(crate) fn copy_and_hash(mut src: impl Read, mut dst: impl Write) -> io::Result<String> {
    let mut hasher = Sha256Hasher::default();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = match src.read(&mut buf) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if n == 0 {
            break;
        }
        dst.write_all(&buf[..n])?;
        hasher.update(&buf[..n]);
    }
    dst.flush()?;
    Ok(hasher.finish())
}

pub fn reader_sha256_hex(src: impl Read) -> io::Result<String> {
    copy_and_hash(src, io::sink())
}

pub fn file_sha256_hex(path: &Path) -> io::Result<String> {
    reader_sha256_hex(crate::retry_transient_fs(|| File::open(path))?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digest_format_requires_exactly_64_ascii_hex_digits() {
        assert!(is_sha256_hex(&"09aF".repeat(16)));
        for invalid in [
            "a".repeat(63),
            "0".repeat(65),
            "g".repeat(64),
            "４".repeat(21) + "0",
            " ".to_owned() + &"a".repeat(63),
        ] {
            assert!(!is_sha256_hex(&invalid));
        }
    }

    #[test]
    fn streaming_and_one_shot_match_known_sha256_vectors() {
        for (bytes, expected) in [
            (
                &b""[..],
                "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            ),
            (
                &b"abc"[..],
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            ),
            (
                &vec![b'a'; 1_000_000][..],
                "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0",
            ),
        ] {
            let mut copy = Vec::new();
            assert_eq!(copy_and_hash(bytes, &mut copy).unwrap(), expected);
            assert_eq!(copy, bytes);
            assert_eq!(sha256_hex(bytes), expected);
            assert_eq!(reader_sha256_hex(bytes).unwrap(), expected);
        }
    }
}
