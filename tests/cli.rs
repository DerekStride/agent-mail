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
        .stderr(predicate::str::contains("HTTP backend not implemented"));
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
