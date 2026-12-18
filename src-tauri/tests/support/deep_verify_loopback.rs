use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use std::{thread, time::Duration};

pub const KEY: &str = "SYNTHETIC_M3B_IPC_KEY";

pub fn start() -> (String, Arc<AtomicUsize>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/tenant", listener.local_addr().unwrap());
    let requests = Arc::new(AtomicUsize::new(0));
    let count = requests.clone();
    let driver = thread::spawn(move || {
        listener.set_nonblocking(true).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        for route in ["responses/input_tokens", "responses"] {
            let socket = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(std::time::Instant::now() < deadline, "missing request");
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(err) => panic!("listen failure: {err}"),
                }
            };
            exchange(socket, KEY, |method, path, payload| {
                assert_eq!(method, "POST");
                assert_eq!(path, format!("/tenant/v1/{route}"));
                assert_eq!(payload["model"], "fixture-model");
                count.fetch_add(1, Ordering::Release);
                let response = if route.ends_with("input_tokens") {
                    json!({"input_tokens": 63})
                } else {
                    json!({"usage":{"input_tokens":63,"output_tokens":12},"output":[KEY]})
                };
                (200, response)
            });
        }
    });
    (url, requests, driver)
}

pub fn exchange(
    mut socket: TcpStream,
    key: &str,
    reply: impl FnOnce(&str, &str, Value) -> (u16, Value),
) {
    socket.set_nonblocking(false).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut reader = BufReader::new(&mut socket);
    let mut first = String::new();
    reader.read_line(&mut first).unwrap();
    let mut request = first.split_ascii_whitespace();
    let method = request.next().unwrap();
    let path = request.next().unwrap();
    let mut length = 0;
    let mut authorized = false;
    let expected_header = match path.split('/').nth(1) {
        Some("anthropic") => "x-api-key",
        Some("gemini") => "x-goog-api-key",
        _ => "authorization",
    };
    let mut line = String::new();
    loop {
        line.clear();
        assert_ne!(reader.read_line(&mut line).unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        let (name, value) = line.split_once(':').unwrap();
        let name = name.to_ascii_lowercase();
        if matches!(
            name.as_str(),
            "authorization" | "x-api-key" | "x-goog-api-key"
        ) {
            assert!(!authorized);
            assert_eq!(name, expected_header);
            if name == "authorization" {
                assert_eq!(value.trim(), format!("Bearer {key}"));
            } else {
                assert_eq!(value.trim(), key);
            }
            authorized = true;
        } else if name == "content-length" {
            length = value.trim().parse::<usize>().unwrap();
        }
    }
    assert!(length <= 512 * 1024);
    let mut bytes = vec![0; length];
    reader.read_exact(&mut bytes).unwrap();
    assert!(authorized);
    let payload = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    let (status, response) = reply(method, path, payload);
    let data = serde_json::to_vec(&response).unwrap();
    write!(socket, "HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", data.len()).unwrap();
    socket.write_all(&data).unwrap();
    socket.flush().unwrap();
}
