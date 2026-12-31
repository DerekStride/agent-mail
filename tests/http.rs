#[path = "specs/support.rs"]
mod support;

use agent_mail::http::{self, SqliteStore};
use predicates::prelude::*;
use serde_json::Value;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    thread,
    time::Duration,
};
use support::{cli, json};

fn request(socket: &mut TcpStream) -> (String, String, Vec<u8>) {
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut reader = BufReader::new(socket);
    let mut first = String::new();
    reader.read_line(&mut first).unwrap();
    let mut headers = String::new();
    loop {
        let mut line = String::new();
        assert!(reader.read_line(&mut line).unwrap() > 0);
        if line == "\r\n" {
            break;
        }
        headers.push_str(&line.to_ascii_lowercase());
    }
    let len = headers
        .lines()
        .find_map(|line| line.strip_prefix("content-length:")?.trim().parse().ok())
        .unwrap_or(0);
    let mut body = vec![0; len];
    reader.read_exact(&mut body).unwrap();
    (first.trim_end().to_owned(), headers, body)
}

fn response(socket: &mut TcpStream, status: &str, content_type: &str, body: &str) {
    write!(socket, "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
}

#[test]
fn http_cli_preserves_mail_operations() {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteStore::new(root.path().join("server.db")).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        for expected in [
            http::DELIVER,
            http::SCAN,
            http::SCAN,
            http::READ,
            http::RECEIPT,
            http::READ,
            http::RECEIPT,
            http::DISCARD,
            http::RECEIPT,
            http::READ,
            http::RECEIPT,
        ] {
            let (mut socket, _) = listener.accept().unwrap();
            let (first, headers, body) = request(&mut socket);
            assert_eq!(first, format!("POST {expected} HTTP/1.1"));
            assert!(headers.contains("content-type: application/json"));
            let result = match expected {
                http::DELIVER => store
                    .deliver(serde_json::from_slice(&body).unwrap())
                    .map(|()| Value::Null),
                http::SCAN => store
                    .scan(serde_json::from_slice(&body).unwrap())
                    .map(|v| serde_json::to_value(v).unwrap()),
                http::READ => store
                    .read(serde_json::from_slice(&body).unwrap())
                    .map(Value::String),
                http::RECEIPT => store
                    .receipt(serde_json::from_slice(&body).unwrap())
                    .map(|v| serde_json::to_value(v).unwrap()),
                http::DISCARD => store
                    .discard(serde_json::from_slice(&body).unwrap())
                    .map(|()| Value::Null),
                _ => unreachable!(),
            };
            match result {
                Ok(body) => response(&mut socket, "200 OK", "application/json", &body.to_string()),
                Err(http::OperationError::NotFound(message)) => {
                    let failure = http::Failure {
                        kind: http::ErrorKind::NotFound,
                        message,
                    };
                    response(
                        &mut socket,
                        "404 Not Found",
                        "application/json",
                        &serde_json::to_string(&failure).unwrap(),
                    );
                }
                Err(error) => panic!("unexpected server error: {error}"),
            }
        }
    });
    let command = || {
        let mut cmd = cli(&root, Some("http"));
        cmd.env("AGENT_MAIL_HTTP_URL", &base)
            .timeout(Duration::from_secs(5));
        cmd
    };
    let address = json(command().args(["addr", "bob", "--json"]));
    assert_eq!(address["mailbox"], format!("{base}#bob"));
    assert!(!root.path().join("server.db").exists());
    let sent = json(command().args([
        "send",
        "--to",
        "bob",
        "--from",
        "alice",
        "--subject",
        "handoff",
        "--body",
        "secret body",
        "--json",
    ]));
    let id = sent["id"].as_str().unwrap();
    assert_eq!(sent["mailbox"], address["mailbox"]);
    let all = json(command().args(["scan", "--all", "--json"]));
    let bob = json(command().args(["scan", "--to", "bob", "--json"]));
    assert_eq!(all, bob);
    assert_eq!(
        bob,
        serde_json::json!([{"id": id, "mailbox": address["mailbox"], "sender": "alice", "subject": "handoff"}])
    );
    command()
        .args(["read", "--peek", id])
        .assert()
        .success()
        .stdout(predicate::str::ends_with("\n\nsecret body\n"));
    let receipt = || json(command().args(["receipt", id, "--json"]));
    assert_eq!(receipt()["state"], "unread");
    command().args(["read", id]).assert().success();
    assert_eq!(receipt()["state"], "read");
    command().args(["discard", id]).assert().success();
    assert_eq!(receipt()["state"], "discarded");
    command().args(["read", id]).assert().failure().stderr(
        predicate::str::contains("404 Not Found")
            .and(predicate::str::contains("no message with ID")),
    );
    command()
        .args(["receipt", "01ARZ3NDEKTSV4RRFFQ69G5FAV"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("not in any inbox"));
    server.join().unwrap();
    assert!(!root.path().join("bob").exists());
}

#[test]
fn server_operations_validate_before_opening_sqlite() {
    let root = tempfile::tempdir().unwrap();
    let db = root.path().join("server.db");
    let store = SqliteStore::new(db.clone()).unwrap();
    let deliver = http::Deliver {
        recipient: "bob".into(),
        message: http::Message {
            id: "01ARZ3NDEKTSV4RRFFQ69G5FAV".into(),
            sender: "alice".into(),
            to: "bob".into(),
            date: "2026-12-30T17:45:00Z".into(),
            subject: "valid\nInjected: header".into(),
            body: "hello".into(),
            reply_to: None,
            in_reply_to: None,
        },
    };
    assert!(matches!(
        store.deliver(deliver),
        Err(http::OperationError::Invalid(_))
    ));
    assert!(matches!(
        store.scan(http::Scan {
            recipient: Some("../bob".into())
        }),
        Err(http::OperationError::Invalid(_))
    ));
    assert!(matches!(
        store.discard(http::Discard {
            id: "invalid".into()
        }),
        Err(http::OperationError::Invalid(_))
    ));
    assert!(!db.exists());
}

#[test]
fn watch_translates_sse_to_json_lines() {
    let root = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let (first, headers, _) = request(&mut socket);
        assert_eq!(
            first,
            "GET /v1/agent-mail/watch?recipient=a%20%2B%26b HTTP/1.1"
        );
        assert!(headers.contains("accept: text/event-stream"));
        response(&mut socket, "200 OK", "text/event-stream; charset=utf-8", concat!(
            ": keep-alive\r\n\r\n",
            "data: {\"reset\":true,\r\ndata: \"added\":[],\"removed\":[]}\r\n\r\n",
            "event: message\n",
            "data: {\"reset\":false,\"added\":[{\"id\":\"message\",\"recipient\":\"a +&b\",\"sender\":\"alice\",\"subject\":\"test\"}],\"removed\":[]}\n\n",
            "data: {\"reset\":false,\"added\":[],\"removed\":[\"message\"]}\n\n",
            "data: incomplete frame",
        ));
    });
    let output = cli(&root, Some("http"))
        .env("AGENT_MAIL_HTTP_URL", &base)
        .args(["watch", "--to", "a +&b"])
        .timeout(Duration::from_secs(5))
        .assert()
        .failure()
        .stderr(predicate::str::contains("HTTP watch disconnected"))
        .get_output()
        .stdout
        .clone();
    let events: Vec<Value> = String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(events, serde_json::json!([
        {"reset":true,"added":[],"removed":[]},
        {"reset":false,"added":[{"id":"message","mailbox":format!("{base}#a%20%2B%26b"),"sender":"alice","subject":"test"}],"removed":[]},
        {"reset":false,"added":[],"removed":["message"]}
    ]).as_array().unwrap().as_slice());
    server.join().unwrap();
}
