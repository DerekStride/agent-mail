use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(
    name = "agent-mail",
    version,
    about = "Local message bus for coding agents",
    long_about = "agent-mail delivers messages between coding-agent sessions and humans using local storage or an HTTP service."
)]
pub struct Cli {
    /// Mail storage backend
    #[arg(long, global = true, value_enum, env = "AGENT_MAIL_BACKEND")]
    pub backend: Option<Backend>,

    /// SQLite database filename (only used with the sqlite backend)
    #[arg(long, global = true, env = "AGENT_MAIL_SQLITE_PATH")]
    pub sqlite_path: Option<PathBuf>,

    /// HTTP service base URL (only used with the http backend)
    #[arg(long, global = true, env = "AGENT_MAIL_HTTP_URL")]
    pub http_url: Option<String>,

    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Deliver a message to an agent inbox
    Send(SendArgs),
    /// List unread messages for one recipient or all inboxes
    Scan(ScanArgs),
    /// Stream unread header changes as JSON Lines
    Watch {
        #[arg(long, value_name = "SESSION_ID")]
        to: String,
    },
    /// Print the resolved inbox address for a recipient
    Addr(AddrArgs),
    /// Read a message by ID
    Read(ReadArgs),
    /// Soft-delete a message
    Discard(DiscardArgs),
    /// Report whether a sent message is unread, read, or absent
    Receipt(ReceiptArgs),
    /// Output the agent-facing communication workflow
    Prime(PrimeArgs),
}

#[derive(Debug, Args)]
pub struct SendArgs {
    /// Recipient session ID, canonical name, or agent slug
    #[arg(long, value_name = "ID")]
    pub to: String,

    /// Sender ID; defaults to AGENT_MAIL_ID or "unknown"
    #[arg(long, value_name = "ID")]
    pub from: Option<String>,

    /// Address to use when composing a reply
    #[arg(long, value_name = "ID")]
    pub reply_to: Option<String>,

    /// Subject line
    #[arg(long, value_name = "TEXT")]
    pub subject: Option<String>,

    /// Message ID this message replies to
    #[arg(long, value_name = "MSGID")]
    pub in_reply_to: Option<String>,

    /// Inline message body
    #[arg(short = 'm', long, value_name = "TEXT", conflicts_with = "body_file")]
    pub body: Option<String>,

    /// Read the message body from a file
    #[arg(long, value_name = "PATH", conflicts_with = "body")]
    pub body_file: Option<PathBuf>,

    /// Print a structured JSON delivery receipt
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ScanArgs {
    /// Recipient ID whose unread messages should be listed
    #[arg(long, value_name = "ID", conflicts_with = "all")]
    pub to: Option<String>,

    /// List unread messages in every agent inbox
    #[arg(long, conflicts_with = "to")]
    pub all: bool,

    /// Print unread messages as JSON
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct AddrArgs {
    /// Recipient session ID, canonical name, or agent slug
    #[arg(value_name = "RECIPIENT")]
    pub recipient: String,

    /// Print the resolved address as JSON
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct DiscardArgs {
    /// Message ID to discard
    #[arg(value_name = "MSGID")]
    pub message_id: String,
}

#[derive(Debug, Args)]
pub struct ReadArgs {
    /// Message ID to read
    #[arg(value_name = "MSGID")]
    pub message_id: String,

    /// Print without marking the message read
    #[arg(long)]
    pub peek: bool,
}

#[derive(Debug, Args)]
pub struct ReceiptArgs {
    /// Message ID printed by send
    #[arg(value_name = "MSGID")]
    pub message_id: String,

    /// Print the receipt as JSON
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
#[command(about = "Output the agent-facing communication workflow")]
pub struct PrimeArgs {}

#[derive(Debug, Clone, Copy, clap::ValueEnum, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    Filesystem,
    Sqlite,
    Http,
}
