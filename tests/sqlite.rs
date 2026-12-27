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
        "sqlite:{}/agent-mail/mail.sqlite3#{to}",
        root.path().display()
    )
}

fn assert_delivery(root: &TempDir, to: &str, id: &str, read: bool) {
    let path = root.path().join("agent-mail/mail.sqlite3");
    assert!(path.is_file());
    let db =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    let row: (String, bool) = db
        .query_row(
            "SELECT recipient,is_read FROM agent_mail_messages WHERE id=?",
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
    let db = rusqlite::Connection::open(root.path().join("agent-mail/mail.sqlite3")).unwrap();
    let read_count: i64 = db
        .query_row(
            "SELECT sum(is_read) FROM agent_mail_messages WHERE discarded",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(read_count, 1);
}

#[test]
fn sqlite_refuses_an_unrelated_database() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("agent-mail");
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

const VERSIONS:&str="CREATE TABLE IF NOT EXISTS agent_tools_schema_versions (tool TEXT PRIMARY KEY NOT NULL, version INTEGER NOT NULL CHECK (version >= 1));";

// A standalone peer with a deliberately newer schema, independent of the SQ binary.
fn initialize_peer(path: &std::path::Path) {
    let mut db = rusqlite::Connection::open(path).unwrap();
    db.busy_timeout(std::time::Duration::from_secs(15)).unwrap();
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    let app: i64 = tx
        .pragma_query_value(None, "application_id", |r| r.get(0))
        .unwrap();
    if app == 0 {
        tx.execute_batch("PRAGMA application_id=0x4147544C;")
            .unwrap();
    } else {
        assert_eq!(app, 0x4147544C);
    }
    tx.execute_batch(VERSIONS).unwrap();
    tx.execute_batch(
        "INSERT INTO agent_tools_schema_versions VALUES('sq',99);
        CREATE TABLE sq_fixture(value TEXT); INSERT INTO sq_fixture VALUES('keep');",
    )
    .unwrap();
    tx.commit().unwrap();
}

#[test]
fn shared_database_bootstraps_in_either_order_and_concurrently() {
    for order in ["peer", "mail", "concurrent"] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("shared.db");
        let send = || {
            command(&root)
                .arg("--sqlite-path")
                .arg(&path)
                .args(["send", "--to", "bob", "-m", "hello"])
                .assert()
                .success();
        };
        match order {
            "peer" => {
                initialize_peer(&path);
                send();
            }
            "mail" => {
                send();
                initialize_peer(&path);
            }
            _ => std::thread::scope(|s| {
                let peer = s.spawn(|| initialize_peer(&path));
                send();
                peer.join().unwrap();
            }),
        }
        send();
        let db = rusqlite::Connection::open(&path).unwrap();
        let info:(i64,i64,String)=db.query_row("SELECT application_id,user_version,journal_mode FROM pragma_application_id,pragma_user_version,pragma_journal_mode",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
        assert_eq!(info, (0x4147544C, 0, "wal".into()));
        let rows: (i64, i64, String, i64) = db
            .query_row(
                "SELECT
            (SELECT version FROM agent_tools_schema_versions WHERE tool='agent-mail'),
            (SELECT version FROM agent_tools_schema_versions WHERE tool='sq'),
            (SELECT value FROM sq_fixture), (SELECT count(*) FROM agent_mail_messages)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(rows, (1, 99, "keep".into(), 2));
    }
}

#[test]
fn rejects_foreign_experimental_and_future_schemas_before_wal() {
    for sql in ["PRAGMA application_id=123;", "PRAGMA application_id=1095582028; PRAGMA user_version=1;",
        "PRAGMA application_id=0x4147544C; INSERT INTO agent_tools_schema_versions VALUES('agent-mail',2);"]{
        let root=tempfile::tempdir().unwrap();
        let path=root.path().join("existing.db");
        let db=rusqlite::Connection::open(&path).unwrap();
        db.execute_batch(VERSIONS).unwrap();
        db.execute_batch(sql).unwrap();
        drop(db);
        let before=fs::read(&path).unwrap();
        command(&root).arg("--sqlite-path").arg(&path).args(["scan","--all"]).assert().failure()
            .stderr(predicate::str::contains(if sql.contains("INSERT"){"unsupported agent-mail schema version"}else{"unrecognized"}));
        assert_eq!(fs::read(&path).unwrap(),before);
    }
}

#[test]
fn symlinked_parent_works_but_database_symlinks_are_refused() {
    use std::os::unix::fs::symlink;
    let root = tempfile::tempdir().unwrap();
    let real = root.path().join("physical");
    let alias = root.path().join("alias");
    fs::create_dir(&real).unwrap();
    symlink(&real, &alias).unwrap();
    let path = alias.join("nested/exact.db");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, []).unwrap();
    command(&root)
        .arg("--sqlite-path")
        .arg(&path)
        .args(["send", "--to", "bob", "-m", "test"])
        .assert()
        .success();
    let physical = real.join("nested/exact.db");
    let before = fs::read(&physical).unwrap();
    assert!(!before.is_empty());
    let link = alias.join("link.db");
    symlink(&physical, &link).unwrap();
    command(&root)
        .arg("--sqlite-path")
        .arg(link)
        .args(["send", "--to", "bob", "-m", "bad"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("symlink"));
    assert_eq!(fs::read(physical).unwrap(), before);
}

#[test]
fn allocated_empty_database_is_unchanged() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("allocated.db");
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch("VACUUM")
        .unwrap();
    let before = fs::read(&path).unwrap();
    assert!(!before.is_empty());
    command(&root)
        .arg("--sqlite-path")
        .arg(&path)
        .args(["scan", "--all"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("unrecognized"));
    assert_eq!(fs::read(path).unwrap(), before);
}

#[test]
fn blocked_send_rechecks_version_after_upgrade() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("upgrade.db");
    command(&root)
        .arg("--sqlite-path")
        .arg(&path)
        .args(["scan", "--all"])
        .assert()
        .success();
    let mut db = rusqlite::Connection::open(&path).unwrap();
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    assert_eq!(
        tx.execute(
            "UPDATE agent_tools_schema_versions SET version=2 WHERE tool='agent-mail'",
            []
        )
        .unwrap(),
        1
    );
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_agent-mail"))
        .env("XDG_CONFIG_HOME", root.path())
        .env("PATH", "/usr/bin:/bin")
        .args(["--backend", "sqlite", "--sqlite-path"])
        .arg(&path)
        .args(["send", "--to", "bob", "-m", "blocked"])
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(child.try_wait().unwrap().is_none());
    tx.commit().unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("unsupported agent-mail schema version 2")
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM agent_mail_messages", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}
