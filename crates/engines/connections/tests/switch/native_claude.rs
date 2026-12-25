//! Real Claude Code CLI, production route switches, isolated files and synthetic loopback SSE.
use super::*;

#[test]
#[ignore = "requires CCA_TEST_CLAUDE_BIN and Node.js"]
fn native_claude_resume_through_both_route_changes() {
    let bin = PathBuf::from(std::env::var_os("CCA_TEST_CLAUDE_BIN").unwrap());
    assert!(bin.is_absolute());
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    let e = f.engine();
    let client = Client::ClaudeCode;
    let cfg = fixture_file(&f.home, "settings.json", br#"{"env":{"EDITOR":"vim"}}"#);
    let project = tmp.path().join("empty");
    fs::create_dir_all(&project).unwrap();
    let run = |round: u8| {
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/switch/cli_fixture.cjs");
        let status = Command::new("node")
            .arg(script)
            .arg(&bin)
            .arg(&f.home)
            .arg(round.to_string())
            .current_dir(&project)
            .status()
            .unwrap();
        assert!(status.success(), "CLI round {round}");
    };
    run(1);
    select_on(&e, &f.home, client, Selection::Provider(&profile(), KEY));
    assert_eq!(json_file(&cfg)["env"]["ANTHROPIC_AUTH_TOKEN"], KEY);
    run(2);
    select_on(&e, &f.home, client, official());
    assert_file(&cfg, br#"{"env":{"EDITOR":"vim"}}"#);
    run(3);
}

#[test]
#[ignore = "requires CCA_TEST_CLAUDE_BIN and Node.js"]
fn native_claude_same_endpoint_saved_key_roundtrip() {
    let bin = PathBuf::from(std::env::var_os("CCA_TEST_CLAUDE_BIN").unwrap());
    assert!(bin.is_absolute());
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    let client = Client::ClaudeCode;
    let original = br#"{"env":{"EDITOR":"vim"}}"#;
    let cfg = fixture_file(&f.home, "settings.json", original);
    let project = tmp.path().join("empty");
    fs::create_dir_all(&project).unwrap();
    run_saved_routes(&f, client, |round| {
        if matches!(round, 1 | 4) {
            assert_file(&cfg, original);
        } else {
            let key = if round == 3 { ROTATED_KEY } else { KEY };
            assert_eq!(json_file(&cfg)["env"]["ANTHROPIC_AUTH_TOKEN"], key);
        }
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/switch/cli_fixture.cjs");
        let status = Command::new("node")
            .arg(script)
            .arg(&bin)
            .arg(&f.home)
            .arg(round.to_string())
            .arg("rotate")
            .current_dir(&project)
            .status()
            .unwrap();
        assert!(status.success(), "CLI rotation {round}");
    });
}
