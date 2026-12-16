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
    fn inject(&mut self, id: &str, marker: &str) {
        self.request("thread/inject_items",json!({"threadId":id,"items":[
     {"type":"message","role":"user","content":[{"type":"input_text","text":marker}]},
     {"type":"message","role":"assistant","content":[{"type":"output_text","text":"synthetic reply"}]}
   ]}));
    }
}

#[test]
#[ignore = "requires CCA_TEST_CODEX_BIN with thread/inject_items support"]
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
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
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
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap() == 0 || line.trim().is_empty() {
                    break;
                }
                if let Some(raw) = line.to_lowercase().strip_prefix("content-length:") {
                    size = raw.trim().parse::<usize>().unwrap();
                }
            }
            assert!(size < 8 * 1024 * 1024);
            reader.read_exact(&mut vec![0; size]).unwrap();
            if !first.starts_with("POST /v1/responses ") {
                let _ = stream.write_all(
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
                continue;
            }
            let body=[
            json!({"type":"response.created","response":{"id":"resp_1","status":"in_progress"}}),
            json!({"type":"response.output_item.done","output_index":0,"item":{"id":"msg_1","type":"message","role":"assistant","status":"completed","content":[{"type":"output_text","text":"SYNTHETIC-REPLY"}]}}),
            json!({"type":"response.completed","response":{"id":"resp_1","status":"completed","output":[]}}),
            ].into_iter().map(|msg|format!("data: {msg}\n\n")).collect::<String>();
            write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
            return true;
        }
        false
    });
    let mut server = Server::start(home, &project);
    let original = server.request("thread/start",
        json!({"cwd":project,"sandbox":"read-only","approvalPolicy":"never","ephemeral":false,"config":{"openai_base_url":url}}));
    assert_eq!(original["thread"]["modelProvider"], "openai");
    let id = original["thread"]["id"].as_str().unwrap();
    server.request(
        "turn/start",
        json!({"threadId":id,"input":[{"type":"text","text":"ORIGINAL-3294","text_elements":[]}]}),
    );
    let done = server
        .responses
        .recv_timeout(Duration::from_secs(25))
        .unwrap();
    assert_eq!(done["method"], "turn/completed");
    assert_eq!(
        done["params"]["turn"]["status"], "completed",
        "{}",
        done["params"]["turn"]["error"]
    );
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
    let fork = server.request("thread/fork", json!({"threadId":id,"cwd":project}));
    let branch = fork["thread"]["id"].as_str().unwrap();
    assert_ne!(id, branch);
    assert_eq!(fork["thread"]["forkedFromId"], id);
    assert_eq!(fork["thread"]["modelProvider"], CODEX_PROVIDER_ID);
    server.inject(branch, "BRANCH-5831");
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
        assert_eq!(turns.contains("BRANCH-5831"), target == branch);
        if target == branch {
            assert_eq!(thread["forkedFromId"], id);
        }
    }
}
