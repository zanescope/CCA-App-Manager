//! Local, generated records only. Reports first append and steady-state median.
use std::{
    fs::{self, File},
    io::{BufWriter, Write},
    time::Instant,
};
use tx_engine::AuditRecord;
use workbench::audit_store::AuditStore;

fn row(id: usize) -> AuditRecord {
    AuditRecord {
        timestamp: "2026-12-26T00:00:00Z".into(),
        app: "codex".into(),
        action: "localize".into(),
        tx_id: Some(format!("fixture-{id}")),
        root_id: Some(format!("root-{}", id % 3)),
        target_path: "app.asar".into(),
        before_sha256: Some("0".repeat(64)),
        after_sha256: Some("a".repeat(64)),
        backup_path: None,
        files: vec![],
        note: "local fixture".into(),
    }
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    for segment in 1..=3 {
        let mut file = BufWriter::new(File::create_new(
            root.join(format!("audit-202612-{segment:03}.jsonl")),
        )?);
        for i in 0..5000 {
            serde_json::to_writer(&mut file, &row(segment * 5000 + i))?;
            file.write_all(b"\n")?;
        }
        file.flush()?;
    }
    let path = root.join("audit.jsonl");
    let store = AuditStore::open(path.clone());
    let mut elapsed = vec![];
    for i in 0..22 {
        let record = row(20000 + i);
        let start = Instant::now();
        store.try_push(record)?;
        elapsed.push(start.elapsed().as_micros());
    }
    let first = elapsed.remove(0);
    elapsed.sort_unstable();
    store.try_push(row(5000))?;
    assert_eq!(fs::read_to_string(&path)?.lines().count(), 22);
    println!(
        "15000 rows across 3 archives, first_us {first}, next_21_median_us {}, next_21_p95_us {}",
        elapsed[10], elapsed[19]
    );
    Ok(())
}
