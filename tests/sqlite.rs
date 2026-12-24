#[path = "specs/mail.rs"]
mod mail;
#[path = "specs/support.rs"]
mod support;
use assert_cmd::Command;
use predicates::prelude::*;
use std::fs;
use tempfile::TempDir;

fn command(root: &TempDir) -> Command {
    support::cli(root, Some("sqlite"))
}
fn mailbox(root: &TempDir, to: &str) -> String {
    format!(
        "sqlite:{}/.agent-mail/mail.sqlite3#{to}",
        root.path().display()
    )
}

fn assert_delivery(root: &TempDir, to: &str, id: &str, read: bool) {
    let path = root.path().join(".agent-mail/mail.sqlite3");
    assert!(path.is_file());
    let db =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    let row: (String, bool) = db
        .query_row(
            "SELECT recipient,is_read FROM messages WHERE id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(row, (to.to_owned(), read));
    assert!(!root.path().join(to).join("inbox").exists());
}

#[test]
fn discard_preserves_read_state() {
    let root = tempfile::tempdir().unwrap();
    for read in [true, false] {
        let sent =
            support::json(command(&root).args(["send", "--to", "bob", "-m", "test", "--json"]));
        let id = sent["id"].as_str().unwrap();
        if read {
            command(&root).args(["read", id]).assert().success();
        }
        command(&root).args(["discard", id]).assert().success();
        assert_delivery(&root, "bob", id, read);
    }
    let db = rusqlite::Connection::open(root.path().join(".agent-mail/mail.sqlite3")).unwrap();
    let read_count: i64 = db
        .query_row(
            "SELECT sum(is_read) FROM messages WHERE discarded",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(read_count, 1);
}

#[test]
fn sqlite_refuses_an_unrelated_database() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join(".agent-mail");
    fs::create_dir(&dir).unwrap();
    let path = dir.join("mail.sqlite3");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE unrelated(data TEXT); INSERT INTO unrelated VALUES ('keep');")
        .unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    command(&root)
        .args(["send", "--to", "bob", "-m", "hello"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("unrecognized"));
    assert_eq!(fs::read(path).unwrap(), before);
}
