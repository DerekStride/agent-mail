#[path = "specs/mail.rs"]
mod mail;
#[path = "specs/support.rs"]
mod support;
use assert_cmd::Command;

use tempfile::TempDir;

fn command(root: &TempDir) -> Command {
    support::cli(root, Some("filesystem"))
}
fn mailbox(root: &TempDir, to: &str) -> String {
    root.path().join(to).join("inbox").display().to_string()
}

fn assert_delivery(root: &TempDir, to: &str, id: &str, read: bool) {
    let inbox = root.path().join(to).join("inbox");
    let file = format!("{id}.md");
    assert_eq!(inbox.join("new").join(&file).is_file(), !read);
    assert_eq!(inbox.join("cur").join(&file).is_file(), read);
    assert!(!root.path().join(".agent-mail/mail.sqlite3").exists());
}

#[test]
fn discard_moves_unread_message_to_trash() {
    let root = tempfile::tempdir().unwrap();
    let message_id = String::from_utf8(
        command(&root)
            .args(["send", "--to", "receiver", "--body", "discard me"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .unwrap()
    .trim()
    .to_string();

    let source = root
        .path()
        .join("receiver/inbox/new")
        .join(format!("{message_id}.md"));
    let destination = root
        .path()
        .join("receiver/inbox/.Trash/new")
        .join(format!("{message_id}.md"));

    command(&root)
        .args(["discard", &message_id])
        .assert()
        .success();

    assert!(!source.exists());
    assert!(destination.is_file());
}

#[test]
fn discard_preserves_read_maildir_state() {
    let root = tempfile::tempdir().unwrap();
    let message_id = String::from_utf8(
        command(&root)
            .args(["send", "--to", "receiver", "--body", "read then discard"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .unwrap()
    .trim()
    .to_string();

    command(&root)
        .args(["read", &message_id])
        .assert()
        .success();
    command(&root)
        .args(["discard", &message_id])
        .assert()
        .success();

    assert!(root
        .path()
        .join("receiver/inbox/.Trash/cur")
        .join(format!("{message_id}.md"))
        .is_file());
    assert!(!root
        .path()
        .join("receiver/inbox/.Trash/new")
        .join(format!("{message_id}.md"))
        .exists());
}
