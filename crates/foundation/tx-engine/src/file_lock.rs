//! Bounded lock acquisition for short registry, audit and vault updates.
use std::{fs::File, io, time::Duration};

pub fn lock_file(file: &File) -> io::Result<()> {
    acquire(file, Duration::from_secs(2), false)
}

pub fn lock_file_shared(file: &File) -> io::Result<()> {
    acquire(file, Duration::from_secs(2), true)
}

/// Use an operation-specific deadline for writers that must serialize
/// recovery or large file rotation under the same OS lock.
pub fn lock_file_for(file: &File, budget: Duration) -> io::Result<()> {
    acquire(file, budget, false)
}

fn acquire(file: &File, budget: Duration, shared: bool) -> io::Result<()> {
    let start = std::time::Instant::now();
    let mut delay = Duration::from_millis(5);
    loop {
        match if shared {
            file.try_lock_shared()
        } else {
            file.try_lock()
        } {
            Ok(()) => return Ok(()),
            Err(std::fs::TryLockError::Error(error)) => return Err(error),
            Err(std::fs::TryLockError::WouldBlock) => {}
        }
        let remaining = budget.saturating_sub(start.elapsed());
        if remaining.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "文件仍被其他操作占用",
            ));
        }
        std::thread::sleep(remaining.min(delay));
        delay = (delay * 2).min(Duration::from_millis(100));
        if start.elapsed() >= budget {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "文件仍被其他操作占用",
            ));
        }
    }
}

#[test]
fn owner_cannot_block_a_mutation_past_its_deadline() {
    use std::{fs, sync::mpsc};
    let path = std::env::temp_dir().join(format!("cca-file-lock-{}", std::process::id()));
    let owner = File::create_new(&path).unwrap();
    let other = File::options().read(true).write(true).open(&path).unwrap();
    owner.try_lock().unwrap();
    let (tx, rx) = mpsc::channel();
    let keeper = std::thread::spawn(move || {
        let _ = rx.recv_timeout(Duration::from_millis(500));
        drop(owner);
    });
    let shared = acquire(&other, Duration::from_millis(20), true);
    let result = acquire(&other, Duration::from_millis(20), false);
    let _ = tx.send(());
    keeper.join().unwrap();
    drop(other);
    fs::remove_file(path).unwrap();
    assert_eq!(shared.unwrap_err().kind(), io::ErrorKind::TimedOut);
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
}
