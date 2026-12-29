use super::*;
use std::{fs::OpenOptions, io::Write, path::Path};

const TRASH_DIR: &str = ".Trash";
pub(super) struct Maildir(pub PathBuf);

impl Maildir {
    fn inbox(&self, recipient: &str) -> PathBuf {
        self.0.join(recipient).join("inbox")
    }
}

impl MailStore for Maildir {
    fn watch(&self, recipient: &str) -> Result<()> {
        let inbox = self.inbox(recipient);
        watch::stream(|| {
            ensure_maildir(&inbox)?;
            Ok((watch::Target::inbox(inbox.canonicalize()?), || {
                self.unread(Some(recipient))
            }))
        })
    }

    fn address(&self, recipient: &str) -> String {
        self.inbox(recipient).display().to_string()
    }

    fn deliver(&self, recipient: &str, msg: &Message) -> Result<()> {
        let msgid = &msg.id;
        let message = msg.render();
        let path = self.inbox(recipient);
        let inbox = ensure_maildir(&path)?;
        let tmp = inbox.join("tmp").join(format!("{msgid}.md"));
        let destination = inbox.join("new").join(format!("{msgid}.md"));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .with_context(|| format!("creating temporary message {}", tmp.display()))?;
        file.write_all(message.as_bytes())
            .with_context(|| format!("writing temporary message {}", tmp.display()))?;
        file.sync_all()
            .with_context(|| format!("flushing temporary message {}", tmp.display()))?;
        drop(file);

        fs::rename(&tmp, &destination).with_context(|| {
            format!(
                "atomically delivering message from {} to {}",
                tmp.display(),
                destination.display()
            )
        })?;
        Ok(())
    }

    fn unread(&self, recipient: Option<&str>) -> Result<Vec<ScanEntry>> {
        let mut inboxes = match recipient {
            Some(id) => vec![self.inbox(id)],
            None => discover_inboxes(&self.0)?,
        };
        inboxes.sort();

        let mut entries = Vec::new();
        for inbox in inboxes {
            for message in unread_messages(&inbox)? {
                let message_id = message
                    .file_stem()
                    .and_then(|name| name.to_str())
                    .context("unread message has no valid filename")?;
                let from =
                    message_header(&message, "From")?.unwrap_or_else(|| "unknown".to_string());
                let subject = message_header(&message, "Subject")?.unwrap_or_default();

                entries.push(ScanEntry {
                    mailbox: inbox.display().to_string(),
                    id: message_id.to_string(),
                    sender: from,
                    subject,
                });
            }
        }
        Ok(entries)
    }

    fn read(&self, message_id: &str, peek: bool) -> Result<String> {
        let (inbox, message) = find_message_by_id(&self.0, message_id)?
            .with_context(|| format!("no message with ID '{message_id}'"))?;

        let contents = fs::read_to_string(&message)
            .with_context(|| format!("reading message {}", message.display()))?;

        if !peek
            && message
                .parent()
                .is_some_and(|parent| parent.ends_with("new"))
        {
            let destination = inbox.join("cur").join(
                message
                    .file_name()
                    .context("message path has no filename")?,
            );
            fs::create_dir_all(inbox.join("cur"))
                .with_context(|| format!("creating {}", inbox.join("cur").display()))?;
            fs::rename(&message, &destination).with_context(|| {
                format!(
                    "marking message read by moving {} to {}",
                    message.display(),
                    destination.display()
                )
            })?;
        }

        Ok(contents)
    }

    fn discard(&self, message_id: &str) -> Result<()> {
        let Some((inbox, source)) = find_message_by_id(&self.0, message_id)? else {
            return Ok(());
        };
        let state = source
            .parent()
            .and_then(Path::file_name)
            .and_then(|name| name.to_str())
            .context("message path has no state")?;

        let trash = inbox.join(TRASH_DIR);
        for directory in ["tmp", "new", "cur"] {
            fs::create_dir_all(trash.join(directory))
                .with_context(|| format!("creating {}", trash.join(directory).display()))?;
        }
        let filename = source.file_name().context("message path has no filename")?;
        let destination = trash.join(state).join(filename);
        fs::rename(&source, &destination).with_context(|| {
            format!(
                "soft-deleting message by moving {} to {}",
                source.display(),
                destination.display()
            )
        })?;
        Ok(())
    }

    fn status(&self, message_id: &str) -> Result<Option<(String, &'static str)>> {
        for inbox in discover_inboxes(&self.0)? {
            // Follow rename order so a concurrent read cannot hide a receipt.
            let state = if existing_message(&inbox, "new", message_id).is_some() {
                "unread"
            } else if existing_message(&inbox, "cur", message_id).is_some() {
                "read"
            } else if existing_message(&inbox, ".Trash/cur", message_id).is_some()
                || existing_message(&inbox, ".Trash/new", message_id).is_some()
            {
                "discarded"
            } else {
                continue;
            };

            let recipient = inbox
                .parent()
                .and_then(Path::file_name)
                .and_then(|name| name.to_str())
                .unwrap_or("unknown");
            return Ok(Some((recipient.to_owned(), state)));
        }
        Ok(None)
    }
}

fn ensure_maildir(inbox: &Path) -> Result<&Path> {
    for directory in ["tmp", "new", "cur"] {
        fs::create_dir_all(inbox.join(directory))
            .with_context(|| format!("creating {}", inbox.join(directory).display()))?;
    }
    Ok(inbox)
}

fn find_message_by_id(root: &Path, message_id: &str) -> Result<Option<(PathBuf, PathBuf)>> {
    for inbox in discover_inboxes(root)? {
        for state in ["new", "cur"] {
            if let Some(path) = existing_message(&inbox, state, message_id) {
                return Ok(Some((inbox, path)));
            }
        }
    }
    Ok(None)
}

fn existing_message(inbox: &Path, state: &str, message_id: &str) -> Option<PathBuf> {
    let path = inbox.join(state).join(format!("{message_id}.md"));
    path.is_file().then_some(path)
}

fn unread_messages(inbox: &Path) -> Result<Vec<PathBuf>> {
    let mut messages = read_dir_or_empty(&inbox.join("new"))?
        .into_iter()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "md"))
        .collect::<Vec<_>>();
    messages.sort_by(|left, right| left.file_name().cmp(&right.file_name()));
    Ok(messages)
}

fn message_header(path: &Path, header: &str) -> Result<Option<String>> {
    let contents = fs::read_to_string(path)
        .with_context(|| format!("reading message headers from {}", path.display()))?;
    let prefix = format!("{header}: ");
    Ok(contents
        .lines()
        .take_while(|line| !line.is_empty())
        .find_map(|line| line.strip_prefix(&prefix).map(ToOwned::to_owned)))
}

fn discover_inboxes(root: &Path) -> Result<Vec<PathBuf>> {
    let mut inboxes = Vec::new();
    for entry in read_dir_or_empty(root)? {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }

        let direct = path.join("inbox");
        if direct.is_dir() {
            inboxes.push(direct);
        }
    }
    Ok(inboxes)
}

fn read_dir_or_empty(path: &Path) -> Result<Vec<fs::DirEntry>> {
    match fs::read_dir(path) {
        Ok(entries) => entries
            .collect::<std::result::Result<Vec<_>, _>>()
            .with_context(|| format!("reading directory {}", path.display())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error).with_context(|| format!("reading directory {}", path.display())),
    }
}
