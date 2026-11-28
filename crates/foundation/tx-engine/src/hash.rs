//! SHA-256 helpers owned directly by `tx-engine` so generic transactions stay independent of ASAR.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;

use sha2::{Digest, Sha256};

pub fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// One bounded buffer feeds both the durable copy and the digest of exactly those bytes.
pub(crate) fn copy_and_hash(mut src: impl Read, mut dst: impl Write) -> io::Result<String> {
    let mut hasher = Sha256::new();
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
    Ok(format!("{:x}", hasher.finalize()))
}

pub fn file_sha256_hex(path: &Path) -> io::Result<String> {
    copy_and_hash(crate::retry_transient_fs(|| File::open(path))?, io::sink())
}
