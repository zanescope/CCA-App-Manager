//! Read-only Windows verification control. Supply Codex, Claude and
//! Antigravity EXE paths, then the number of simultaneous trios (1..=4).
//! No host is launched and no file paths are included in the results.
#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use electron_state::{CodeSignatureStatus, PlatformSignatureVerifier, SignatureVerifier};
    use std::{path::PathBuf, sync::Barrier, time::Instant};

    let mut args = std::env::args_os().skip(1);
    let mut targets = Vec::new();
    for (app, verifier) in [
        ("codex", PlatformSignatureVerifier::for_openai_codex()),
        ("claude", PlatformSignatureVerifier::for_anthropic_claude()),
        (
            "antigravity",
            PlatformSignatureVerifier::for_google_antigravity(),
        ),
    ] {
        let path = PathBuf::from(args.next().ok_or("missing host")?).canonicalize()?;
        if !path.is_file() || path.parent().is_none() {
            return Err("expected a host executable".into());
        }
        targets.push((app, verifier, path));
    }
    let trios = args
        .next()
        .ok_or("missing concurrency")?
        .to_string_lossy()
        .parse::<usize>()?;
    if !(1..=4).contains(&trios) || args.next().is_some() {
        return Err("expected three host paths followed by 1, 2, 3 or 4".into());
    }
    let check = |mode: &str, (app, verifier, path): &(&str, PlatformSignatureVerifier, PathBuf)| {
        let start = Instant::now();
        let status = verifier.verify_installation(path.parent().unwrap(), Some(path));
        let outcome = match &status {
            CodeSignatureStatus::VerifiedOfficial { .. } => "official",
            CodeSignatureStatus::UnsignedOrUnverified => "unsigned-or-unverified",
            CodeSignatureStatus::VerificationUnavailable { .. } => "probe-unavailable",
            CodeSignatureStatus::VerificationFailed { .. } => "rejected",
        };
        println!("{mode} {app} {outcome} {}ms", start.elapsed().as_millis());
        matches!(status, CodeSignatureStatus::VerifiedOfficial { .. })
    };
    let mut passed = true;
    for target in &targets {
        passed &= check("serial", target);
    }
    let start = Barrier::new(trios * targets.len());
    std::thread::scope(|scope| {
        let mut workers = Vec::new();
        for target in targets.iter().cycle().take(trios * targets.len()) {
            workers.push(scope.spawn(|| {
                start.wait();
                check("concurrent", target)
            }));
        }
        for worker in workers {
            passed &= worker.join().expect("signature worker");
        }
    });
    if !passed {
        return Err("official verification did not complete successfully for every input".into());
    }
    Ok(())
}

#[cfg(not(windows))]
fn main() -> Result<(), &'static str> {
    Err("requires Windows Authenticode")
}
