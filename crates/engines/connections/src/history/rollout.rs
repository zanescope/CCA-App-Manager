use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, Read, Write},
    ops::Range,
    path::{Path, PathBuf},
    time::Instant,
};

use serde::Deserialize;
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};

use super::{deny_link, scoped_path, Change, HistoryError, JsonProvider, Result};

pub(super) const ROOTS: [&str; 2] = ["sessions", "archived_sessions"];

pub(super) fn is_rollout_path(path: &Path) -> bool {
    ROOTS.iter().any(|root| path.starts_with(root))
        && path.extension().is_some_and(|ext| ext == "jsonl")
}

pub(super) fn files(home: &Path) -> Result<Vec<PathBuf>> {
    collect_files(home, None)
}

fn collect_files(home: &Path, deadline: Option<Instant>) -> Result<Vec<PathBuf>> {
    let mut result = Vec::new();
    let mut dirs = Vec::new();
    for name in ROOTS {
        let path = scoped_path(home, Path::new(name))?;
        if path.try_exists()? {
            dirs.push(PathBuf::from(name));
        }
    }
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(scoped_path(home, &dir)?)? {
            super::check_deadline(deadline)?;
            let entry = entry?;
            let path = dir.join(entry.file_name());
            let meta = fs::symlink_metadata(entry.path())?;
            if fs_guard::is_redirect(&entry.path(), &meta)? {
                return Err(HistoryError::UnsafePath);
            }
            if meta.is_dir() {
                dirs.push(path)
            } else if is_rollout_path(&path) {
                if !meta.is_file() {
                    return Err(HistoryError::UnsafePath);
                }
                result.push(path);
            }
        }
    }
    result.sort();
    Ok(result)
}

#[derive(Deserialize)]
struct Envelope<'a> {
    #[serde(rename = "type")]
    kind: Option<String>,
    #[serde(borrow)]
    payload: Option<&'a RawValue>,
}

pub(super) struct Header {
    pub id: String,
    pub provider: JsonProvider,
    insert: usize,
    value: Option<Range<usize>>,
    member: Option<Range<usize>>,
}

fn skip_space(bytes: &[u8], at: &mut usize) {
    while bytes.get(*at).is_some_and(u8::is_ascii_whitespace) {
        *at += 1;
    }
}

fn take<'a, T: Deserialize<'a>>(bytes: &'a [u8], at: &mut usize) -> Result<T> {
    let mut values = serde_json::Deserializer::from_slice(&bytes[*at..]).into_iter::<T>();
    let value = values
        .next()
        .ok_or(HistoryError::Format)?
        .map_err(|_| HistoryError::Format)?;
    *at += values.byte_offset();
    Ok(value)
}

impl Header {
    fn parse(line: &[u8]) -> Result<Option<Self>> {
        if line.iter().all(u8::is_ascii_whitespace) {
            return Ok(None);
        }
        let event: Envelope = serde_json::from_slice(line).map_err(|_| HistoryError::Format)?;
        if event.kind.as_deref() != Some("session_meta") {
            return Ok(None);
        }
        let payload = event.payload.ok_or(HistoryError::Format)?.get().as_bytes();
        if payload.first() != Some(&b'{') {
            return Err(HistoryError::Format);
        }
        let base = payload.as_ptr() as usize - line.as_ptr() as usize;
        let mut at = 1;
        let mut previous_comma = None;
        let mut id = None;
        let mut value = None;
        let mut member = None;
        let mut provider = JsonProvider(None);
        loop {
            skip_space(payload, &mut at);
            if payload.get(at) == Some(&b'}') {
                break;
            }
            let key_start = at;
            let key: String = take(payload, &mut at)?;
            skip_space(payload, &mut at);
            if payload.get(at) != Some(&b':') {
                return Err(HistoryError::Format);
            }
            at += 1;
            skip_space(payload, &mut at);
            let value_start = at;
            let raw: &RawValue = take(payload, &mut at)?;
            let value_end = at;
            skip_space(payload, &mut at);
            if key == "id" {
                let text: String =
                    serde_json::from_str(raw.get()).map_err(|_| HistoryError::Format)?;
                if text.is_empty() || id.replace(text).is_some() {
                    return Err(HistoryError::Format);
                }
            } else if key == "model_provider" {
                if value.is_some() {
                    return Err(HistoryError::Format);
                }
                provider = JsonProvider(Some(raw.get().to_owned()));
                provider.value()?;
                value = Some(base + value_start..base + value_end);
                member = Some(if payload.get(at) == Some(&b',') {
                    base + key_start..base + at + 1
                } else {
                    base + previous_comma.unwrap_or(key_start)..base + value_end
                });
            }
            if payload.get(at) == Some(&b'}') {
                break;
            }
            if payload.get(at) != Some(&b',') {
                return Err(HistoryError::Format);
            }
            previous_comma = Some(at);
            at += 1;
        }
        Ok(Some(Self {
            id: id.ok_or(HistoryError::Format)?,
            provider,
            insert: base + 1,
            value,
            member,
        }))
    }

    fn edited(&self, line: &[u8], target: &JsonProvider) -> Result<Vec<u8>> {
        target.value()?;
        let (range, insert) = match (&self.value, &target.0) {
            (Some(range), Some(raw)) => (range.clone(), raw.as_bytes().to_vec()),
            (Some(_), None) => (self.member.clone().ok_or(HistoryError::Format)?, Vec::new()),
            (None, Some(raw)) => (
                self.insert..self.insert,
                format!("\"model_provider\":{raw},").into_bytes(),
            ),
            (None, None) => return Ok(line.to_vec()),
        };
        let mut result = Vec::with_capacity(line.len() + insert.len());
        result.extend_from_slice(&line[..range.start]);
        result.extend_from_slice(&insert);
        result.extend_from_slice(&line[range.end..]);
        Ok(result)
    }
}

fn open_reader(path: &Path) -> Result<BufReader<File>> {
    let mut options = OpenOptions::new();
    options.read(true);
    // Deny uncoordinated open writers while constructing/replacing the sibling on Windows.
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1 | 4); // FILE_SHARE_READ | FILE_SHARE_DELETE
    }
    Ok(BufReader::new(options.open(path)?))
}

pub(super) fn read_header(path: &Path) -> Result<Option<Header>> {
    let mut line = Vec::new();
    open_reader(path)?.read_until(b'\n', &mut line)?;
    Header::parse(&line)
}

/// Sibling/fork rollouts can share one session_meta ID. Never choose the first
/// match. Other threads can still be writing, so only deny writers on the
/// selected file, when it is re-opened for the compare-and-set.
pub(super) fn unique_thread_path(home: &Path, id: &str, deadline: Instant) -> Result<PathBuf> {
    const HEADER_LIMIT: u64 = 2 * 1024 * 1024;
    let mut selected = None;
    let mut line = Vec::new();
    for relative in collect_files(home, Some(deadline))? {
        super::check_deadline(Some(deadline))?;
        let path = scoped_path(home, &relative)?;
        line.clear();
        let reader = BufReader::new(File::open(&path)?);
        if reader.take(HEADER_LIMIT + 1).read_until(b'\n', &mut line)? as u64 > HEADER_LIMIT {
            return Err(HistoryError::Format);
        }
        if Header::parse(&line)?.is_some_and(|h| h.id == id) && selected.replace(path).is_some() {
            return Err(HistoryError::Conflict);
        }
    }
    selected.ok_or(HistoryError::Conflict)
}

pub(super) fn locations(home: &Path) -> Result<std::collections::BTreeMap<String, Vec<PathBuf>>> {
    let mut map: std::collections::BTreeMap<String, Vec<PathBuf>> =
        std::collections::BTreeMap::new();
    for rel in files(home)? {
        if let Some(header) = read_header(&super::scoped_path(home, &rel)?)? {
            map.entry(header.id).or_default().push(rel);
        }
    }
    Ok(map)
}

pub(super) fn clear_stage(path: &Path) -> Result<()> {
    deny_link(path)?;
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

pub(super) fn apply(
    path: &Path,
    change: &Change<JsonProvider>,
    forward: bool,
    tag: &str,
) -> Result<()> {
    let (before, after) = change.endpoints(forward);
    let mut reader = open_reader(path)?;
    let mut line = Vec::new();
    reader.read_until(b'\n', &mut line)?;
    let header = Header::parse(&line)?.ok_or(HistoryError::Conflict)?;
    if header.id != change.id {
        return Err(HistoryError::Conflict);
    }
    let stage = tx_engine::tx_scoped_sibling_path(path, tag, "tmp");
    clear_stage(&stage)?;
    if &header.provider == after {
        tx_engine::sync_parent(path)?;
        return Ok(());
    }
    if &header.provider != before {
        return Err(HistoryError::Conflict);
    }
    let edited = header.edited(&line, after)?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut out = options.open(&stage)?;
    let result = (|| {
        let mut original = Sha256::new();
        original.update(&line);
        out.write_all(&edited)?;
        let mut buffer = [0u8; 65536];
        loop {
            let n = reader.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            original.update(&buffer[..n]);
            out.write_all(&buffer[..n])?;
        }
        out.set_permissions(reader.get_ref().metadata()?.permissions())?;
        out.sync_all()?;
        drop(out);
        deny_link(path)?;
        if tx_engine::file_sha256_hex(path)? != format!("{:x}", original.finalize()) {
            return Err(HistoryError::Conflict);
        }
        tx_engine::atomic_replace_file_with_tx_id(&stage, path, tag)?;
        tx_engine::sync_parent(path)?;
        Ok(())
    })();
    if result.is_err() {
        clear_stage(&stage)?;
    }
    result
}
