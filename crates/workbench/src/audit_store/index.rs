//! In-memory hints only. Each cold, replaced or unstamped segment goes
//! through the full checked JSONL scanner, under the stable ledger lock.
use super::*;
use electron_state::FileStamp;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

#[derive(Default)]
pub(super) struct LedgerIndex {
    segments: HashMap<PathBuf, Segment>,
    #[cfg(test)]
    pub(super) rebuilds: usize,
}
struct Segment {
    stamp: Option<FileStamp>,
    tail: Tail,
    offsets: HashMap<u64, Vec<u64>>,
}
fn fingerprint(tx: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    tx.hash(&mut hasher);
    hasher.finish()
}
impl Segment {
    fn add(&mut self, record: &AuditRecord, offset: u64) {
        if let Some(tx) = record.tx_id.as_deref() {
            self.offsets
                .entry(fingerprint(tx))
                .or_default()
                .push(offset);
        }
    }
    fn candidates(
        &self,
        mut file: &File,
        tx: Option<&str>,
        visit: &mut impl FnMut(AuditRecord) -> io::Result<()>,
    ) -> io::Result<()> {
        if let Some(rows) = tx.and_then(|id| self.offsets.get(&fingerprint(id))) {
            for offset in rows {
                file.seek(SeekFrom::Start(*offset))?;
                let mut line = Vec::new();
                BufReader::new(file).read_until(b'\n', &mut line)?;
                // A collision only costs an extra read. same_event still compares the
                // original tx, installation, action and historical rollback form.
                visit(
                    parse_line(&line, true)?
                        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))?,
                )?;
            }
        }
        Ok(())
    }
}
impl LedgerIndex {
    pub(super) fn inspect(
        &mut self,
        path: &Path,
        file: &File,
        active: bool,
        stamp: Option<FileStamp>,
        tx: Option<&str>,
        visit: &mut impl FnMut(AuditRecord) -> io::Result<()>,
    ) -> io::Result<Tail> {
        if let Some(hit) = self
            .segments
            .get(path)
            .filter(|s| stamp.is_some() && s.stamp == stamp)
        {
            hit.candidates(file, tx, visit)?;
            return Ok(hit.tail);
        }
        #[cfg(test)]
        {
            self.rebuilds += 1;
        }
        let mut segment = Segment {
            stamp,
            tail: Tail::default(),
            offsets: HashMap::new(),
        };
        segment.tail = scan_offsets(file, active, |row, offset| {
            segment.add(&row, offset);
            visit(row)
        })?;
        let tail = segment.tail;
        if self.segments.len() >= 512 && !self.segments.contains_key(path) {
            self.segments.clear();
        }
        self.segments.insert(path.to_owned(), segment);
        Ok(tail)
    }
    pub(super) fn synced(&mut self, path: &Path, appended: Option<&AuditRecord>, len: u64) {
        let Some(segment) = self.segments.get_mut(path) else {
            return;
        };
        if let Some(row) = appended {
            segment.add(
                row,
                segment.tail.valid_len + u64::from(segment.tail.needs_newline),
            );
        }
        segment.tail = Tail {
            valid_len: len,
            needs_newline: false,
        };
        segment.stamp =
            FileStamp::read(path).filter(|_| fs::metadata(path).is_ok_and(|m| m.len() == len));
    }
}
