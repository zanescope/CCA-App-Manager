//! Exercise the same generator used by the desktop commands in independent processes.
use std::{
    collections::HashSet,
    env, fs,
    io::Read,
    process::{Command, Stdio},
};

const OUTPUT: &str = "CCA_TEST_TX_ID_OUTPUT";
const PER_CHILD: usize = 512;

#[test]
#[ignore = "started by concurrent_and_restarted_processes_generate_distinct_tx_ids"]
fn emit_tx_ids() {
    let mut start = [0u8; 1];
    std::io::stdin().read_exact(&mut start).unwrap();
    let ids: Vec<_> = (0..PER_CHILD)
        .map(|_| tx_engine::next_tx_id("test-prefix"))
        .collect();
    fs::write(env::var_os(OUTPUT).unwrap(), ids.join("\n")).unwrap();
}

#[test]
fn concurrent_and_restarted_processes_generate_distinct_tx_ids() {
    use std::io::Write;
    let dir = env::temp_dir().join(tx_engine::next_tx_id("cca-tx-id-test"));
    fs::create_dir(&dir).unwrap();
    let mut seen = HashSet::new();
    for wave in 0..2 {
        let mut children: Vec<_> = (0..4)
            .map(|index| {
                let file = dir.join(format!("{wave}-{index}"));
                let child = Command::new(env::current_exe().unwrap())
                    .args(["--exact", "emit_tx_ids", "--ignored"])
                    .env(OUTPUT, &file)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .spawn()
                    .unwrap();
                (child, file)
            })
            .collect();
        for (child, _) in &mut children {
            child.stdin.take().unwrap().write_all(&[1]).unwrap();
        }
        for (mut child, file) in children {
            assert!(child.wait().unwrap().success());
            let batch = fs::read_to_string(file).unwrap();
            assert_eq!(batch.lines().count(), PER_CHILD);
            for (sequence, id) in batch.lines().enumerate() {
                tx_engine::validate_id(id).unwrap();
                let parts: Vec<_> = id
                    .strip_prefix("test-prefix-")
                    .unwrap()
                    .split('-')
                    .collect();
                assert_eq!(parts.len(), 4);
                assert!(parts[0].parse::<u64>().unwrap() > 0);
                assert_eq!(parts[1].parse::<u32>().unwrap(), child.id());
                assert_eq!(parts[2].parse::<usize>().unwrap(), sequence);
                assert_eq!(parts[3].len(), 32);
                assert!(parts[3].bytes().all(|b| b.is_ascii_hexdigit()));
                assert!(seen.insert(id.to_string()), "duplicate transaction ID {id}");
            }
        }
    }
    assert_eq!(seen.len(), PER_CHILD * 8);
    fs::remove_dir_all(dir).unwrap();
}
