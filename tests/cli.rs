//! Backend selection and cross-store isolation intentionally use the default CLI environment.
#[path = "specs/support.rs"]
mod support;
use assert_cmd::Command;
use predicates::prelude::*;
use std::fs;
use support::json;
use tempfile::TempDir;

fn command(root: &TempDir) -> Command {
    support::cli(root, None)
}
fn sqlite(root: &TempDir) -> Command {
    let mut cmd = command(root);
    cmd.env("AGENT_MAIL_BACKEND", "sqlite");
    cmd
}

#[test]
fn backend_selection_is_explicit_and_stores_are_independent() {
    let root = tempfile::tempdir().unwrap();
    command(&root)
        .args(["--backend", "http", "send", "--to", "bob", "-m", "hello"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("HTTP backend requires --http-url"));
    command(&root)
        .args(["--backend", "other", "scan", "--all"])
        .assert()
        .failure();
    let addr = json(sqlite(&root).args(["addr", "bob", "--json"]));
    assert!(addr["mailbox"].as_str().unwrap().starts_with("sqlite:"));
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    let file = json(sqlite(&root).args([
        "send",
        "--backend",
        "filesystem",
        "--to",
        "bob",
        "-m",
        "original",
        "--json",
    ]));
    sqlite(&root)
        .args(["scan", "--all", "--json"])
        .assert()
        .success()
        .stdout("[]\n");
    let db = json(command(&root).args([
        "--backend",
        "sqlite",
        "send",
        "--to",
        "bob",
        "-m",
        "separate",
        "--json",
    ]));
    assert_eq!(db["mailbox"], addr["mailbox"]);
    let scan = json(command(&root).args(["scan", "--all", "--json"]));
    assert_eq!(scan.as_array().unwrap().len(), 1);
    assert_eq!(scan[0]["id"], file["id"]);
    command(&root)
        .args(["read", file["id"].as_str().unwrap()])
        .assert()
        .success()
        .stdout(predicate::str::ends_with("original\n"));
}

#[test]
fn config_and_overrides_select_exact_database_files() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("config/agent-mail");
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("config.toml");
    fs::write(&file, "backend='sqlite'\n[sqlite]\npath='shared.db'").unwrap();
    let scan = ["scan", "--all"];
    command(&root)
        .current_dir(root.path())
        .env("AGENT_MAIL_SQLITE_PATH", "env.db")
        .args(["--sqlite-path", "flag.db", "scan", "--all"])
        .assert()
        .success();
    assert!(root.path().join("flag.db").is_file());
    assert!(!root.path().join("env.db").exists());
    command(&root)
        .current_dir(root.path())
        .env("AGENT_MAIL_SQLITE_PATH", "env.db")
        .args(scan)
        .assert()
        .success();
    assert!(root.path().join("env.db").is_file());
    assert!(!dir.join("shared.db").exists());

    command(&root)
        .env("AGENT_MAIL_BACKEND", "filesystem")
        .args(scan)
        .assert()
        .success();
    command(&root)
        .env("AGENT_MAIL_BACKEND", "http")
        .args(scan)
        .assert()
        .failure()
        .stderr(predicate::str::contains("HTTP backend requires --http-url"));
    command(&root)
        .env("AGENT_MAIL_BACKEND", "http")
        .args(["--backend", "filesystem", "scan", "--all"])
        .assert()
        .success();
    assert!(!dir.join("shared.db").exists());
    command(&root).args(scan).assert().success();
    assert!(dir.join("shared.db").is_file());
    assert!(!root.path().join("agent-mail").exists());

    fs::write(&file, "backend = [").unwrap();
    command(&root)
        .args(scan)
        .assert()
        .failure()
        .stderr(predicate::str::contains("config.toml"));
}

#[test]
fn http_url_precedence_and_backend_selection() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("config/agent-mail");
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("config.toml");
    fs::write(&file, "backend='http'\n[http]\nurl='http://config:3000/'").unwrap();
    let addr = ["addr", "one agent+friend", "--json"];
    let expected = |host| format!("http://{host}:3000#one%20agent%2Bfriend");
    assert_eq!(
        json(command(&root).args(addr))["mailbox"],
        expected("config")
    );
    assert_eq!(
        json(
            command(&root)
                .env("AGENT_MAIL_HTTP_URL", "http://env:3000")
                .args(addr)
        )["mailbox"],
        expected("env")
    );
    assert_eq!(
        json(
            command(&root)
                .env("AGENT_MAIL_HTTP_URL", "http://env:3000")
                .args(["--http-url", "http://flag:3000"])
                .args(addr)
        )["mailbox"],
        expected("flag")
    );
    for invalid in [
        "https://example.com",
        "http://user:password@example.com",
        "http://localhost?v=1",
        "http://localhost#mail",
    ] {
        command(&root)
            .args(["--http-url", invalid])
            .args(addr)
            .assert()
            .failure();
    }
    fs::write(&file, "[http]\nurl='http://config:3000'").unwrap();
    assert_eq!(
        json(command(&root).args(addr))["mailbox"],
        root.path().join("one agent+friend/inbox").to_str().unwrap()
    );
}

#[test]
fn home_config_path_alone_does_not_opt_in() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join(".config/agent-mail");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("config.toml"), "[sqlite]\npath='demo.db'").unwrap();
    for backend in [None, Some("sqlite")] {
        support::cli(&root, backend)
            .env_remove("XDG_CONFIG_HOME")
            .env("HOME", root.path())
            .args(["scan", "--all"])
            .assert()
            .success();
        assert_eq!(dir.join("demo.db").exists(), backend.is_some());
    }
}

#[test]
fn implicit_sqlite_uses_absolute_xdg_or_home_across_working_directories() {
    for xdg in ["", "relative", "absolute"] {
        let root = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let home = root.path();
        let data = home.join("data");
        let config = home.join("config");
        let (config_base, data_base) = if xdg == "absolute" {
            (config.clone(), data.clone())
        } else {
            (home.join(".config"), home.join(".local/share"))
        };
        fs::create_dir_all(config_base.join("agent-mail")).unwrap();
        fs::write(
            config_base.join("agent-mail/config.toml"),
            "backend='sqlite'",
        )
        .unwrap();
        let run = || {
            let mut cmd = command(&root);
            cmd.env("HOME", home)
                .env("AGENT_MAIL_ROOT", "relative-maildir");
            if xdg == "absolute" {
                cmd.env("XDG_CONFIG_HOME", &config)
                    .env("XDG_DATA_HOME", &data);
            } else {
                cmd.env("XDG_CONFIG_HOME", xdg).env("XDG_DATA_HOME", xdg);
            }
            cmd
        };
        let sent = json(
            run()
                .current_dir(home)
                .args(["send", "--to", "bob", "-m", "hello", "--json"]),
        );
        let scan = json(
            run()
                .current_dir(other.path())
                .args(["scan", "--all", "--json"]),
        );
        assert_eq!(scan[0]["id"], sent["id"]);
        assert!(data_base.join("agent-mail/mail.sqlite3").is_file());
        assert!(!home.join("relative-maildir").exists());
        assert_eq!(fs::read_dir(other.path()).unwrap().count(), 0);
    }
}
