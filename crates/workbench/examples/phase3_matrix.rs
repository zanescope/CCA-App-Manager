//! Backward-compatible example policy only. Use npm run test:replay for desktop builds.
#[path = "../../../tests/package-replay/mod.rs"]
mod matrix;

fn check_fixture_env(compiled: bool, runtime: bool) -> matrix::Result<()> {
    if compiled || runtime {
        return Err("phase3_matrix is fixture-only. Use npm run test:replay -- --track configured --input <directory> with CCA_FLAVOR_CONFIG".into());
    }
    Ok(())
}

fn main() -> matrix::Result<()> {
    check_fixture_env(
        option_env!("CCA_FLAVOR_CONFIG").is_some(),
        std::env::var_os("CCA_FLAVOR_CONFIG").is_some(),
    )?;
    let mut args = std::env::args_os().skip(1);
    let base = std::path::PathBuf::from(args.next().ok_or("fixture directory required")?);
    let client = args
        .next()
        .map(|s| s.into_string().map_err(|_| "invalid client"))
        .transpose()?;
    if args.next().is_some()
        || [
            "CCA_REPLAY_TRACK",
            "CCA_REPLAY_CLIENT",
            "CCA_REPLAY_INPUT",
            "CCA_REPLAY_RUN_ID",
        ]
        .iter()
        .any(|key| std::env::var_os(key).is_some())
    {
        return Err("use test:replay for desktop tracks".into());
    }
    matrix::run(&base, client.as_deref(), "fixture", "fixture", None, None)
}

#[cfg(test)]
mod tests {
    #[test]
    fn fixture_runner_never_accepts_external_configuration() {
        for (built, current) in [(false, true), (true, false), (true, true)] {
            assert!(super::check_fixture_env(built, current).is_err());
        }
        assert!(super::check_fixture_env(false, false).is_ok());
    }
}
