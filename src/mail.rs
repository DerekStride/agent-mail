use std::{
    env, fs,
    io::{self, Read as IoRead},
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fmt::Write as FormatWrite;
use ulid::Ulid;

use crate::cli::{AddrArgs, DiscardArgs, ReadArgs, ReceiptArgs, ScanArgs, SendArgs};
pub const MAIL_ROOT_ENV: &str = "AGENT_MAIL_ROOT";
pub const MAIL_ID_ENV: &str = "AGENT_MAIL_ID";
const DEFAULT_MAIL_ROOT: &str = "/tmp/agent-mail";

pub mod http;
mod maildir;
mod sqlite;
mod watch;

pub(crate) fn store(
    backend: crate::cli::Backend,
    sqlite_path: Option<PathBuf>,
    http_url: Option<String>,
) -> Result<Box<dyn MailStore>> {
    use crate::cli::Backend;
    match backend {
        Backend::Filesystem => Ok(Box::new(maildir::Maildir(mail_root()))),
        Backend::Sqlite => {
            let path = match sqlite_path {
                Some(path) if path.as_os_str().is_empty() => {
                    bail!("SQLite path must be a filename")
                }
                Some(path) => std::path::absolute(path)?,
                None => crate::config::database_path()?,
            };
            Ok(Box::new(sqlite::Sqlite(path)))
        }
        Backend::Http => Ok(Box::new(http::Client::new(&http_url.context(
            "HTTP backend requires --http-url, AGENT_MAIL_HTTP_URL or http.url",
        )?)?)),
    }
}

pub(crate) trait MailStore {
    fn watch(&self, recipient: &str) -> Result<()>;
    fn address(&self, recipient: &str) -> String;
    fn deliver(&self, recipient: &str, msg: &Message) -> Result<()>;
    fn unread(&self, recipient: Option<&str>) -> Result<Vec<ScanEntry>>;
    fn read(&self, id: &str, peek: bool) -> Result<String>;
    fn discard(&self, id: &str) -> Result<()>;
    fn status(&self, id: &str) -> Result<Option<(String, &'static str)>>;
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Message {
    pub id: String,
    pub sender: String,
    pub to: String,
    pub reply_to: Option<String>,
    pub date: String,
    pub in_reply_to: Option<String>,
    pub subject: String,
    pub body: String,
}

impl Message {
    fn render(&self) -> String {
        let Self {
            id: message_id,
            sender: from,
            to,
            reply_to,
            date,
            in_reply_to,
            subject,
            body,
        } = self;
        let mut message = String::new();
        writeln!(message, "From: {from}").unwrap();
        writeln!(message, "To: {to}").unwrap();
        if let Some(reply_to) = reply_to {
            writeln!(message, "Reply-To: {reply_to}").unwrap();
        }
        writeln!(message, "Date: {}", date).unwrap();
        writeln!(message, "Message-ID: {message_id}").unwrap();
        if let Some(in_reply_to) = in_reply_to {
            writeln!(message, "In-Reply-To: {in_reply_to}").unwrap();
        }
        writeln!(message, "Subject: {subject}").unwrap();
        message.push('\n');
        message.push_str(body);
        if !body.ends_with('\n') {
            message.push('\n');
        }
        message
    }
}

pub fn send(store: &dyn MailStore, args: &SendArgs) -> Result<()> {
    let mailbox = resolve_mailbox(&args.to)?;
    let sender_id = args.from.clone().or_else(|| env::var(MAIL_ID_ENV).ok());
    let sender = sender_id
        .as_deref()
        .and_then(optional_agent_id_identity)
        .map(|identity| identity.name)
        .or(sender_id)
        .unwrap_or_else(|| "unknown".to_string());
    let to = mailbox
        .identity
        .as_ref()
        .map(|identity| identity.name.clone())
        .unwrap_or_else(|| args.to.clone());
    let reply_to = args.reply_to.as_deref().map(|value| {
        optional_agent_id_identity(value)
            .map(|identity| identity.name)
            .unwrap_or_else(|| value.to_string())
    });
    let subject = args.subject.as_deref().unwrap_or("(no subject)");
    validate_header("From", &sender)?;
    validate_header("To", &to)?;
    validate_optional_header("Reply-To", reply_to.as_deref())?;
    validate_header("Subject", subject)?;
    validate_optional_header("In-Reply-To", args.in_reply_to.as_deref())?;

    let body = match (&args.body, &args.body_file) {
        (Some(_), Some(_)) => bail!("--body and --body-file are mutually exclusive"),
        (Some(body), None) => body.clone(),
        (None, Some(path)) => fs::read_to_string(path)
            .with_context(|| format!("reading message body from {}", path.display()))?,
        (None, None) => {
            let mut body = String::new();
            io::stdin()
                .read_to_string(&mut body)
                .context("reading message body from stdin")?;
            body
        }
    };

    let msg = Message {
        id: generate_msgid(),
        sender,
        to,
        reply_to,
        date: Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        in_reply_to: args.in_reply_to.clone(),
        subject: subject.to_string(),
        body,
    };
    store.deliver(&mailbox.recipient, &msg)?;
    let address = store.address(&mailbox.recipient);
    let delivered_at = Utc::now();
    if args.json {
        let receipt = SendReceipt {
            id: msg.id,
            recipient: mailbox.recipient,
            sender: msg.sender,
            subject: msg.subject,
            timestamp: delivered_at.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
            mailbox: address,
            state: "delivered",
        };
        println!("{}", serde_json::to_string(&receipt)?);
    } else {
        println!("{}", msg.id);
    }
    Ok(())
}

pub fn addr(store: &dyn MailStore, args: &AddrArgs) -> Result<()> {
    let mailbox = resolve_mailbox(&args.recipient)?;
    let address = store.address(&mailbox.recipient);
    if args.json {
        let recipient = mailbox.recipient;
        let address = AddressResult {
            recipient,
            mailbox: address,
        };
        println!("{}", serde_json::to_string(&address)?);
    } else {
        println!("{}", address);
    }
    Ok(())
}

pub fn watch(store: &dyn MailStore, to: &str) -> Result<()> {
    store.watch(&resolve_mailbox(to)?.recipient)
}

pub fn scan(store: &dyn MailStore, args: &ScanArgs) -> Result<()> {
    match (args.to.as_deref(), args.all) {
        (Some(_), true) | (None, false) => {
            bail!("scan requires exactly one of --to ID or --all")
        }
        _ => {}
    }

    let recipient = args
        .to
        .as_deref()
        .map(resolve_mailbox)
        .transpose()?
        .map(|m| m.recipient);
    let entries = store.unread(recipient.as_deref())?;
    if args.json {
        println!("{}", serde_json::to_string(&entries)?);
    } else if entries.is_empty() {
        println!("(no unread messages)");
    } else {
        for entry in entries {
            println!(
                "{}\t{}\tfrom:{}\t{}",
                entry.mailbox, entry.id, entry.sender, entry.subject
            );
        }
    }
    Ok(())
}

pub fn read(store: &dyn MailStore, args: &ReadArgs) -> Result<()> {
    let id = normalize_message_id(&args.message_id)?;
    print!("{}", store.read(&id, args.peek)?);
    Ok(())
}

pub fn discard(store: &dyn MailStore, args: &DiscardArgs) -> Result<()> {
    store.discard(&normalize_message_id(&args.message_id)?)
}

pub fn receipt(store: &dyn MailStore, args: &ReceiptArgs) -> Result<()> {
    let message_id = normalize_message_id(&args.message_id)?;
    if let Some((recipient, state)) = store.status(&message_id)? {
        let age = message_age_hours(&message_id);
        let delivered = delivered_timestamp(&message_id);
        if args.json {
            let receipt = MessageReceipt {
                id: message_id.clone(),
                recipient: recipient.to_string(),
                state: state.to_string(),
                delivered_at: delivered,
                age_hours: age,
            };
            println!("{}", serde_json::to_string(&receipt)?);
        } else {
            println!("{state}\t{message_id}\tto:{recipient}\tdelivered:{delivered}\t{age}h ago");
        }
        return Ok(());
    }

    bail!("unknown\t{message_id}\tnot in any inbox (never delivered or removed)")
}

fn mail_root() -> PathBuf {
    env::var_os(MAIL_ROOT_ENV)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_MAIL_ROOT))
}

#[derive(Debug, Deserialize, Clone)]
struct IdentityAssignment {
    name: String,
    session_id: String,
}

#[derive(Debug)]
struct ResolvedMailbox {
    recipient: String,
    identity: Option<IdentityAssignment>,
}

#[derive(Debug, Serialize)]
struct SendReceipt {
    id: String,
    recipient: String,
    sender: String,
    subject: String,
    timestamp: String,
    mailbox: String,
    state: &'static str,
}

#[derive(Debug, Serialize)]
pub(crate) struct ScanEntry {
    mailbox: String,
    id: String,
    sender: String,
    subject: String,
}

impl ScanEntry {
    fn from_header(store: &dyn MailStore, header: http::Header) -> Self {
        Self {
            mailbox: store.address(&header.recipient),
            id: header.id,
            sender: header.sender,
            subject: header.subject,
        }
    }

    fn from_event(store: &dyn MailStore, change: http::WatchEvent) -> watch::Change<Self> {
        watch::Change {
            reset: change.reset,
            added: change
                .added
                .into_iter()
                .map(|header| Self::from_header(store, header))
                .collect(),
            removed: change.removed,
        }
    }
}

#[derive(Debug, Serialize)]
struct AddressResult {
    recipient: String,
    mailbox: String,
}

#[derive(Debug, Serialize)]
struct MessageReceipt {
    id: String,
    recipient: String,
    state: String,
    delivered_at: String,
    age_hours: i64,
}

fn resolve_mailbox(input: &str) -> Result<ResolvedMailbox> {
    validate_component(input, "recipient identifier")?;
    let identity = agent_id_identity(input)?;
    let mailbox_id = identity
        .as_ref()
        .map(|assignment| assignment.session_id.as_str())
        .unwrap_or(input);
    validate_component(mailbox_id, "mailbox identifier")?;
    Ok(ResolvedMailbox {
        recipient: mailbox_id.to_owned(),
        identity,
    })
}

fn agent_id_identity(input: &str) -> Result<Option<IdentityAssignment>> {
    let output = match Command::new("agent-id")
        .args(["lookup", input, "--json"])
        .output()
    {
        Ok(output) => output,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(error).with_context(|| format!("running agent-id lookup for {input:?}"));
        }
    };

    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
        if detail.is_empty() {
            bail!(
                "agent-id lookup failed for {input:?} with status {}",
                output.status
            );
        }
        bail!("agent-id lookup failed for {input:?}: {detail}");
    }

    let identity: IdentityAssignment = serde_json::from_slice(&output.stdout)
        .with_context(|| format!("invalid agent-id lookup JSON for {input:?}"))?;
    validate_component(&identity.session_id, "agent-id session ID")?;
    Ok(Some(identity))
}

fn optional_agent_id_identity(input: &str) -> Option<IdentityAssignment> {
    agent_id_identity(input).ok().flatten()
}

fn validate_component(value: &str, label: &str) -> Result<()> {
    if value.is_empty()
        || value == "."
        || value == ".."
        || value.contains('/')
        || value.contains('\0')
    {
        bail!("invalid {label}: {value:?}");
    }
    Ok(())
}

fn validate_header(label: &str, value: &str) -> Result<()> {
    if value.contains('\r') || value.contains('\n') {
        bail!("{label} cannot contain a newline");
    }
    Ok(())
}

fn validate_optional_header(label: &str, value: Option<&str>) -> Result<()> {
    if let Some(value) = value {
        validate_header(label, value)?;
    }
    Ok(())
}

fn generate_msgid() -> String {
    Ulid::generate().to_string()
}

fn normalize_message_id(value: &str) -> Result<String> {
    let filename = Path::new(value)
        .file_name()
        .and_then(|name| name.to_str())
        .context("message ID must be a filename")?;
    let message_id = filename.strip_suffix(".md").unwrap_or(filename);
    if message_id.is_empty() || message_id.contains('/') || message_id.contains('\0') {
        bail!("invalid message ID: {value:?}");
    }
    if Ulid::from_string(message_id).is_err() {
        bail!("message ID must be a valid ULID: {value:?}");
    }
    Ok(message_id.to_string())
}

fn message_timestamp(message_id: &str) -> Option<DateTime<Utc>> {
    let ulid = Ulid::from_string(message_id).ok()?;
    DateTime::<Utc>::from_timestamp_millis(ulid.timestamp_ms() as i64)
}

fn delivered_timestamp(message_id: &str) -> String {
    message_timestamp(message_id)
        .map(|timestamp| timestamp.format("%Y%m%dT%H%M%SZ").to_string())
        .unwrap_or_else(|| message_id.to_string())
}

fn message_age_hours(message_id: &str) -> i64 {
    message_timestamp(message_id)
        .map(|timestamp| (Utc::now() - timestamp).num_hours().max(0))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_format_preserves_mail_headers_and_body() {
        let message = Message {
            sender: "sender".into(),
            to: "receiver".into(),
            reply_to: Some("reply-target".into()),
            date: "2026-08-19T20:00:00Z".into(),
            id: "01D39ZY06FGSCTVN4T2V9PKHFZ".into(),
            in_reply_to: Some("previous".into()),
            subject: "handoff".into(),
            body: "done".into(),
        }
        .render();

        assert_eq!(
            message,
            "From: sender\nTo: receiver\nReply-To: reply-target\nDate: 2026-08-19T20:00:00Z\nMessage-ID: 01D39ZY06FGSCTVN4T2V9PKHFZ\nIn-Reply-To: previous\nSubject: handoff\n\ndone\n"
        );
    }

    #[test]
    fn generated_message_ids_are_ulids() {
        let message_id = generate_msgid();

        assert_eq!(message_id.len(), 26);
        assert!(Ulid::from_string(&message_id).is_ok());
        assert!(message_timestamp(&message_id).is_some());
    }

    #[test]
    fn non_ulid_message_ids_are_rejected() {
        let error = normalize_message_id("20260820T145311Z-93848-834298000-0").unwrap_err();
        assert!(error.to_string().contains("valid ULID"));
    }

    #[test]
    fn recipient_identifiers_cannot_escape_mail_root() {
        let error = resolve_mailbox("../escape").unwrap_err();
        assert!(error.to_string().contains("invalid recipient identifier"));
    }
}
