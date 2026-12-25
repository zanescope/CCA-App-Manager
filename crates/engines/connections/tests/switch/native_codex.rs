//! Opt-in acceptance test. Use the installed App Server, synthetic messages,
//! an in-memory vault and an isolated user home. Local synthetic Responses server and no live keys.
use super::*;
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader},
    process::{Child, Stdio},
    sync::mpsc,
    time::Duration,
};

struct Server {
    child: Child,
    responses: mpsc::Receiver<Value>,
    seq: u32,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.child.stdin.take();
        for _ in 0..50 {
            if self.child.try_wait().unwrap().is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Server {
    fn start(home: &Path, project: &Path) -> Self {
        let binary =
            PathBuf::from(std::env::var_os("CCA_TEST_CODEX_BIN").expect("absolute Codex CLI path"));
        assert!(binary.is_absolute());
        let mut cmd = Command::new(binary);
        cmd.env_clear();
        for name in [
            "PATH",
            "SystemRoot",
            "WINDIR",
            "TEMP",
            "TMP",
            "PATHEXT",
            "COMSPEC",
            "LANG",
        ] {
            if let Some(value) = std::env::var_os(name) {
                cmd.env(name, value);
            }
        }
        for name in [
            "USERPROFILE",
            "HOME",
            "APPDATA",
            "LOCALAPPDATA",
            "CODEX_HOME",
        ] {
            cmd.env(name, home);
        }
        for name in ["HTTPS_PROXY", "HTTP_PROXY", "ALL_PROXY"] {
            cmd.env(name, "http://127.0.0.1:1");
        }
        cmd.env("NO_PROXY", "127.0.0.1")
            .env("OPENAI_API_KEY", "synthetic-local-test");
        let mut child = cmd
            .current_dir(project)
            .arg("app-server")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, responses) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Ok(msg) = serde_json::from_str::<Value>(&line) {
                    if (msg.get("id").is_some() || msg["method"] == "turn/completed")
                        && tx.send(msg).is_err()
                    {
                        break;
                    }
                }
            }
        });
        let mut server = Self {
            child,
            responses,
            seq: 0,
        };
        server.request("initialize",json!({"clientInfo":{"name":"cca_test","version":"1"},"capabilities":{"experimentalApi":true}}));
        writeln!(
            server.child.stdin.as_mut().unwrap(),
            "{}",
            json!({"method":"initialized"})
        )
        .unwrap();
        server
    }
    fn request(&mut self, method: &str, params: Value) -> Value {
        self.seq += 1;
        writeln!(
            self.child.stdin.as_mut().unwrap(),
            "{}",
            json!({"method":method,"params":params,"id":self.seq})
        )
        .unwrap();
        let reply = self
            .responses
            .recv_timeout(Duration::from_secs(30))
            .unwrap_or_else(|err| panic!("{method} {err}"));
        assert_eq!(reply["id"], self.seq);
        if let Some(e) = reply.get("error") {
            panic!("{method}: {e}");
        }
        eprintln!("{method} ok");
        reply["result"].clone()
    }
    fn turn(&mut self, id: &str, marker: &str) {
        self.request(
            "turn/start",
            json!({"threadId":id,"input":[{"type":"text","text":marker,"text_elements":[]}]}),
        );
        let done = self
            .responses
            .recv_timeout(Duration::from_secs(25))
            .unwrap();
        assert_eq!(done["method"], "turn/completed");
        assert_eq!(
            done["params"]["turn"]["status"], "completed",
            "{}",
            done["params"]["turn"]["error"]
        );
    }
}

fn local_endpoint(round: u8) -> (String, std::thread::JoinHandle<bool>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    serve_on(listener, round, false)
}

fn serve_on(
    listener: std::net::TcpListener,
    round: u8,
    rotate: bool,
) -> (String, std::thread::JoinHandle<bool>) {
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let driver = std::thread::spawn(move || {
        use std::io::Read;
        let started = std::time::Instant::now();
        while started.elapsed() < Duration::from_secs(20) {
            let Ok((mut stream, _)) = listener.accept() else {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut reader = BufReader::new(&stream);
            let mut first = String::new();
            reader.read_line(&mut first).unwrap();
            let mut size = 0;
            let mut authenticated = false;
            let mut rotated = false;

            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap() == 0 || line.trim().is_empty() {
                    break;
                }

                rotated |= line
                    .trim()
                    .eq_ignore_ascii_case(&format!("Authorization: Bearer {ROTATED_KEY}"));
                authenticated |= line
                    .trim()
                    .eq_ignore_ascii_case(&format!("Authorization: Bearer {KEY}"));
                if let Some(raw) = line.to_lowercase().strip_prefix("content-length:") {
                    size = raw.trim().parse::<usize>().unwrap();
                }
            }
            assert!(size < 8 * 1024 * 1024);
            let mut data = vec![0; size];
            reader.read_exact(&mut data).unwrap();
            if !first.starts_with("POST /v1/responses ") {
                let _ = stream.write_all(
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
                continue;
            }
            let request: Value = serde_json::from_slice(&data).unwrap();
            let input = request["input"].to_string();
            if !rotate {
                assert!(input.contains("ORIGINAL-3294"));
            }
            assert_eq!(
                authenticated,
                round == 2 || (rotate && round == 5),
                "gateway auth in round {round}"
            );
            assert_eq!(
                rotated,
                rotate && round == 3,
                "rotated auth in round {round}"
            );

            if !rotate && round == 2 {
                assert!(input.contains("SYNTHETIC-REPLY"));
                assert!(input.contains("BRANCH-5831"));
                assert_eq!(request["model"], profile().model);
            }
            if rotate {
                let model = if matches!(round, 1 | 4) {
                    "gpt-5".to_string()
                } else {
                    profile().model
                };
                assert_eq!(request["model"], model);
                for prior in 1..round {
                    assert!(input.contains(&format!("ROTATE-REPLY-{prior}")));
                }
                assert!(input.contains(&format!("ROTATE-TURN-{round}")));
            } else if round == 3 {
                assert_eq!(request["model"], "gpt-5");
                for marker in [
                    "SYNTHETIC-REPLY",
                    "BRANCH-5831",
                    "BRANCH-REPLY",
                    "RETURN-1724",
                ] {
                    assert!(input.contains(marker), "missing {marker}");
                }
            }
            eprintln!("Round {round}: gateway credential routing and history verified");
            let rotation_reply = format!("ROTATE-REPLY-{round}");
            let reply = if rotate {
                &rotation_reply
            } else if round == 3 {
                "RETURN-REPLY"
            } else if round == 2 {
                "BRANCH-REPLY"
            } else {
                "SYNTHETIC-REPLY"
            };
            let body=[
            json!({"type":"response.created","response":{"id":"resp_1","status":"in_progress"}}),
            json!({"type":"response.output_item.done","output_index":0,"item":{"id":"msg_1","type":"message","role":"assistant","status":"completed","content":[{"type":"output_text","text":reply}]}}),
            json!({"type":"response.completed","response":{"id":"resp_1","status":"completed","output":[]}}),
            ].into_iter().map(|msg|format!("data: {msg}\n\n")).collect::<String>();
            write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
            return true;
        }
        false
    });
    (url, driver)
}

#[test]
#[ignore = "requires CCA_TEST_CODEX_BIN with thread/fork support"]
fn native_codex_fork_and_offline_return() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    let project = tmp.path().join("empty-project");
    fs::create_dir_all(&project).unwrap();
    let home = &f.home;
    fs::create_dir_all(home).unwrap();
    fs::write(home.join("config.toml"),"model = 'gpt-5'\ncli_auth_credentials_store = 'file'\ncheck_for_update_on_startup = false\n").unwrap();

    let e = f.engine();
    e.save_provider(home, Client::Codex, &profile(), KEY)
        .unwrap();
    let (url, driver) = local_endpoint(1);
    let mut server = Server::start(home, &project);
    let original = server.request("thread/start",
        json!({"cwd":project,"sandbox":"read-only","approvalPolicy":"never","ephemeral":false,"config":{"openai_base_url":url}}));
    assert_eq!(original["thread"]["modelProvider"], "openai");
    let id = original["thread"]["id"].as_str().unwrap();
    server.turn(id, "ORIGINAL-3294");
    assert!(driver.join().unwrap());
    drop(server);
    let mut server = Server::start(home, &project);
    let old = server.request("thread/resume", json!({"threadId":id,"cwd":project}));
    assert_eq!(old["thread"]["id"], id);
    let turns = server.request(
        "thread/turns/list",
        json!({"threadId":id,"itemsView":"full"}),
    );
    assert!(turns.to_string().contains("ORIGINAL-3294"));
    let layers = server.request("config/read", json!({"includeLayers":true}));
    let layer = layers["layers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["name"]["type"] == "user")
        .unwrap();
    assert_eq!(
        fs::canonicalize(layer["name"]["file"].as_str().unwrap()).unwrap(),
        home.join("config.toml").canonicalize().unwrap()
    );
    let commit = super::codex_live::prepare(&e, home, Slot::Provider);
    server.request("config/batchWrite",json!({"edits":commit.edits,"filePath":layer["name"]["file"],"expectedVersion":layer["version"]}));
    assert_eq!(
        e.recover_codex_live(home, Some(&commit.transaction))
            .unwrap(),
        Slot::Provider
    );
    let (url, driver) = local_endpoint(2);
    let fork = server.request("thread/fork", json!({"threadId":id,"cwd":project,"config":{"model_providers":{(CODEX_PROVIDER_ID):{"base_url":url}}}}));
    let branch = fork["thread"]["id"].as_str().unwrap();
    assert_ne!(id, branch);
    assert_eq!(fork["thread"]["forkedFromId"], id);
    assert_eq!(fork["thread"]["modelProvider"], CODEX_PROVIDER_ID);
    server.turn(branch, "BRANCH-5831");
    assert!(driver.join().unwrap());
    drop(server);
    let provider = |id: &str| {
        f.db()
            .query_row(
                "SELECT model_provider FROM threads WHERE id=?1",
                [id],
                |r| r.get::<_, String>(0),
            )
            .unwrap()
    };
    assert_eq!(provider(id), "openai");
    assert_eq!(provider(branch), CODEX_PROVIDER_ID);
    assert_eq!(
        select_on(&e, home, Client::Codex, official()),
        Slot::Official
    );
    assert_eq!(provider(id), "openai");
    assert_eq!(provider(branch), "openai");
    let mut reopened = Server::start(home, &project);
    for target in [id, branch] {
        let result = reopened.request(
            "thread/read",
            json!({"threadId":target,"includeTurns":true}),
        );
        let thread = &result["thread"];
        assert_eq!(thread["modelProvider"], "openai");
        let turns = fs::read_to_string(thread["path"].as_str().unwrap()).unwrap();
        let page = reopened.request(
            "thread/turns/list",
            json!({"threadId":target,"itemsView":"full"}),
        );
        assert!(page.to_string().contains("ORIGINAL-3294"));
        assert!(page.to_string().contains("SYNTHETIC-REPLY"));
        for marker in ["BRANCH-5831", "BRANCH-REPLY"] {
            assert_eq!(turns.contains(marker), target == branch);
            assert_eq!(page.to_string().contains(marker), target == branch);
        }
        if target == branch {
            assert_eq!(thread["forkedFromId"], id);
        }
    }

    let (url, driver) = local_endpoint(3);
    // The server may otherwise reuse the last turn's gateway model even
    // after its provider changes. Use the model from the restored settings.
    let restored = reopened.request("config/read", json!({}));
    assert_eq!(restored["config"]["model"], "gpt-5");
    let resume = reopened.request(
        "thread/resume",
        json!({"threadId":branch,"cwd":project,"model":restored["config"]["model"],"config":{"openai_base_url":url}}),
    );
    assert_eq!(resume["thread"]["modelProvider"], "openai");
    reopened.turn(branch, "RETURN-1724");
    assert!(driver.join().unwrap());
    drop(reopened);
    let mut final_server = Server::start(home, &project);
    for target in [id, branch] {
        let page = final_server.request(
            "thread/turns/list",
            json!({"threadId":target,"itemsView":"full"}),
        );
        for marker in ["RETURN-1724", "RETURN-REPLY"] {
            assert_eq!(page.to_string().contains(marker), target == branch);
        }
    }
}

#[test]
#[ignore = "requires CCA_TEST_CODEX_BIN with live provider switching"]
fn native_codex_migrate_one_unloaded_thread_in_place() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    let project = tmp.path().join("empty-project");
    let home = &f.home;
    fs::create_dir_all(&project).unwrap();
    fs::create_dir_all(home).unwrap();
    fs::write(
        home.join("config.toml"),
        "model = 'gpt-5'\ncli_auth_credentials_store = 'file'\ncheck_for_update_on_startup = false\n",
    )
    .unwrap();
    let engine = f.engine();
    engine
        .save_provider(home, Client::Codex, &profile(), KEY)
        .unwrap();

    let mut seed = Server::start(home, &project);
    let (url, driver) = local_endpoint(1);
    let original = seed.request(
        "thread/start",
        json!({
            "cwd": project, "sandbox": "read-only", "approvalPolicy": "never",
            "ephemeral": false, "config": {"openai_base_url": url}
        }),
    );
    let id = original["thread"]["id"].as_str().unwrap();
    seed.turn(id, "ORIGINAL-3294");
    assert!(driver.join().unwrap());
    drop(seed);

    // Start each direction with an unloaded conversation. The live switch, the
    // metadata change, the reread and the next turn must use the same server.
    for (slot, old, new, round, input) in [
        (
            Slot::Provider,
            "openai",
            CODEX_PROVIDER_ID,
            2,
            "BRANCH-5831",
        ),
        (
            Slot::Official,
            CODEX_PROVIDER_ID,
            "openai",
            3,
            "RETURN-1724",
        ),
    ] {
        let mut server = Server::start(home, &project);
        let layers = server.request("config/read", json!({"includeLayers": true}));
        let layer = layers["layers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|layer| layer["name"]["type"] == "user")
            .unwrap();
        let commit = super::codex_live::prepare(&engine, home, slot);
        server.request(
            "config/batchWrite",
            json!({
                "edits": commit.edits, "filePath": layer["name"]["file"],
                "expectedVersion": layer["version"]
            }),
        );
        assert_eq!(
            engine
                .recover_codex_live(home, Some(&commit.transaction))
                .unwrap(),
            slot
        );
        let catalog = server.request("modelProvider/list", json!({}));
        assert_eq!(catalog["defaultProviderId"], new);
        let loaded = server.request("thread/loaded/list", json!({"limit": 50}));
        assert_eq!(loaded["data"], json!([]));
        assert!(loaded["nextCursor"].is_null());
        let read = |server: &mut Server, provider: &str| {
            let result = server.request(
                "thread/read",
                json!({"threadId": id, "includeTurns": false}),
            );
            let thread = &result["thread"];
            assert_eq!(thread["id"], id);
            assert_eq!(thread["modelProvider"], provider);
            assert_eq!(thread["status"]["type"], "notLoaded");
        };
        read(&mut server, old);
        let result = engine.sync_codex_thread(home, id, slot).unwrap();
        assert_eq!(result.slot, slot);
        assert_eq!(
            (result.migrated_databases, result.migrated_rollouts),
            (1, 1)
        );
        read(&mut server, new);

        let settings = server.request("config/read", json!({}));
        let (url, driver) = local_endpoint(round);
        let config = if slot == Slot::Provider {
            json!({"model_providers": {(CODEX_PROVIDER_ID): {"base_url": url}}})
        } else {
            json!({"openai_base_url": url})
        };
        let resumed = server.request(
            "thread/resume",
            json!({
                "threadId": id, "cwd": project, "modelProvider": new,
                "model": settings["config"]["model"], "config": config
            }),
        );
        assert_eq!(resumed["thread"]["id"], id);
        assert_eq!(resumed["thread"]["modelProvider"], new);
        assert_eq!(resumed["model"], settings["config"]["model"]);
        // The loopback endpoint checks every earlier turn, model and credential.
        server.turn(id, input);
        assert!(driver.join().unwrap());
    }
}

#[test]
#[ignore = "requires CCA_TEST_CODEX_BIN with thread resume support"]
fn native_codex_same_endpoint_saved_key_roundtrip() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    let project = tmp.path().join("empty-project");
    let home = &f.home;
    fs::create_dir_all(&project).unwrap();
    fs::create_dir_all(home).unwrap();
    fs::write(home.join("config.toml"),"model = 'gpt-5'\ncli_auth_credentials_store = 'file'\ncheck_for_update_on_startup = false\n").unwrap();
    let client = Client::Codex;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut id = String::new();
    run_saved_routes(&f, client, |round| {
        let mut server = Server::start(home, &project);
        let (url, driver) = serve_on(listener.try_clone().unwrap(), round, true);
        let (provider, config) = if matches!(round, 1 | 4) {
            ("openai", json!({"openai_base_url": url}))
        } else {
            (
                CODEX_PROVIDER_ID,
                json!({"model_providers": {(CODEX_PROVIDER_ID): {"base_url": url}}}),
            )
        };
        let settings = server.request("config/read", json!({}));
        let response = if round == 1 {
            server.request(
                "thread/start",
                json!({"cwd": project, "sandbox": "read-only", "approvalPolicy": "never",
                       "ephemeral": false, "config": config}),
            )
        } else {
            server.request(
                "thread/resume",
                json!({"threadId": id, "cwd": project, "model": settings["config"]["model"],
                       "config": config}),
            )
        };
        if round == 1 {
            id = response["thread"]["id"].as_str().unwrap().to_string();
        }
        assert_eq!(response["thread"]["id"], id);
        assert_eq!(response["thread"]["modelProvider"], provider);
        server.turn(&id, &format!("ROTATE-TURN-{round}"));
        assert!(driver.join().unwrap());
    });
}
