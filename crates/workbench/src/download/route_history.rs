//! Bounded 24h transport hints. Never store paths, query strings, credentials or artifact URLs.
//! These hints affect ordering only, never which sources are authorized.
use super::*;
use std::time::Instant;
use tx_engine::{checked_path, write_atomic_json};

const WINDOW: i64 = 24 * 60 * 60;
const LIMIT: usize = 256;

#[derive(Serialize, Deserialize)]
struct Sample {
    at: i64,
    origin: String,
    success: bool,
    range: Option<bool>,
    bytes_per_sec: u64,
}

fn origin(source: &CatalogSource) -> Option<String> {
    let url = Url::parse(&source.url).ok()?;
    Some(url.origin().ascii_serialization())
}

fn history_path(staging: &Path) -> Option<PathBuf> {
    checked_path(&staging.parent()?.join("download-routes.json")).ok()
}

fn load(path: &Path, now: i64) -> Vec<Sample> {
    use std::io::Read;
    let mut samples: Vec<Sample> = fs::File::open(path)
        .ok()
        .and_then(|file| serde_json::from_reader(file.take(128 * 1024)).ok())
        .unwrap_or_default();
    samples.retain(|s| (now - WINDOW..=now).contains(&s.at));
    samples
}

pub(super) fn record(
    staging: &Path,
    source: &CatalogSource,
    started: Instant,
    bytes: u64,
    success: bool,
    range: Option<bool>,
) {
    let (Some(origin), Some(path)) = (origin(source), history_path(staging)) else {
        return;
    };
    // Serialize concurrent finishes. Losing a hint must never interrupt a download.
    static WRITER: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let Ok(_guard) = WRITER.lock() else { return };
    let at = Utc::now().timestamp();
    let mut samples = load(&path, at);
    let ms = started.elapsed().as_millis().max(1) as u64;
    samples.push(Sample {
        origin,
        at,
        success,
        range,
        bytes_per_sec: bytes.saturating_mul(1000) / ms,
    });
    samples.drain(..samples.len().saturating_sub(LIMIT));
    let _ = write_atomic_json(&path, &samples, &next_tx_id("routes"));
}

fn rank(
    samples: &[Sample],
    source: &CatalogSource,
    partial: bool,
    now: i64,
) -> (i8, bool, u64, u64) {
    let origin = origin(source).unwrap_or_default();
    let mut history = samples.iter().rev().filter(|s| s.origin == origin);
    let supports = if partial {
        history.clone().find_map(|s| s.range)
    } else {
        None
    };
    let recent_failure = history
        .clone()
        .next()
        .is_some_and(|s| !s.success && s.at > now - 900);
    let (mut successes, mut count, mut speed) = (0u64, 0, 0u64);
    for sample in &mut history {
        count += 1;
        if sample.success {
            successes += 1;
            speed = speed.saturating_add(sample.bytes_per_sec);
        }
    }
    // A new route starts neutral. Equal scores preserve the catalog/selected order.
    (
        match supports {
            Some(true) => 1,
            None => 0,
            Some(false) => -1,
        },
        !recent_failure,
        1000 * (successes + 1) / (count + 2),
        speed / successes.max(1),
    )
}

pub(super) fn prioritize(staging: &Path, sources: &mut [CatalogSource], partial: bool) {
    if sources.len() < 2 {
        return;
    }
    let Some(path) = history_path(staging) else {
        return;
    };
    let now = Utc::now().timestamp();
    let samples = load(&path, now);
    if !samples.is_empty() {
        sources.sort_by_cached_key(|s| std::cmp::Reverse(rank(&samples, s, partial, now)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn source(host: &str) -> CatalogSource {
        CatalogSource {
            url: format!("https://{host}/private/item.zip?access=hidden"),
            kind: "mirror".into(),
            region_hint: None,
            priority: 0,
        }
    }
    #[test]
    fn route_hints_survive_a_reload_and_expire_without_leaking_urls() {
        let root = tempfile::tempdir().unwrap();
        let staging = root.path().join("downloads");
        let slow = source("range.example.org");
        let fast = source("fast.example.org");
        let unknown = source("unknown.example.org");
        let start = Instant::now() - std::time::Duration::from_secs(1);
        record(&staging, &slow, start, 4096, true, Some(true));
        record(&staging, &fast, start, 1024 * 1024, true, None);
        let mut routes = vec![unknown.clone(), slow.clone(), fast.clone()];
        prioritize(&staging, &mut routes, false);
        assert_eq!(routes[0].url, fast.url);
        prioritize(&staging, &mut routes, true);
        assert_eq!(routes[0].url, slow.url);
        record(&staging, &slow, Instant::now(), 0, false, Some(false));
        prioritize(&staging, &mut routes, true);
        assert_eq!(routes[2].url, slow.url);
        record(&staging, &fast, Instant::now(), 0, false, None);
        prioritize(&staging, &mut routes, false);
        assert_eq!(routes[0].url, unknown.url);
        let path = history_path(&staging).unwrap();
        let raw = fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("private") && !raw.contains("hidden"));
        assert_eq!(load(&path, Utc::now().timestamp()).len(), 4);
        assert!(load(&path, Utc::now().timestamp() + WINDOW + 1).is_empty());
        fs::write(&path, b"invalid").unwrap();
        let before = routes[0].url.clone();
        prioritize(&staging, &mut routes, true);
        assert_eq!(routes[0].url, before);
    }
}
