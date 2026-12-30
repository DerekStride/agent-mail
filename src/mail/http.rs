//! AgentMail v1 wire types and SQLite operations for an HTTP service.

use super::{sqlite, validate_component, validate_header, validate_optional_header, MailStore};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::{fmt, path::PathBuf};
use ulid::Ulid;

mod client;
pub use super::Message;
pub(super) use client::Client;

pub const DELIVER: &str = "/v1/agent-mail/deliver";
pub const SCAN: &str = "/v1/agent-mail/scan";
pub const READ: &str = "/v1/agent-mail/read";
pub const DISCARD: &str = "/v1/agent-mail/discard";
pub const RECEIPT: &str = "/v1/agent-mail/receipt";
pub const WATCH: &str = "/v1/agent-mail/watch";

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Deliver<T = Message> {
    pub recipient: String,
    pub message: T,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Scan {
    pub recipient: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Read {
    pub id: String,
    pub peek: bool,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Discard {
    pub id: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub id: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ReceiptState {
    pub recipient: String,
    pub state: State,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Unread,
    Read,
    Discarded,
}

impl State {
    fn as_str(self) -> &'static str {
        match self {
            Self::Unread => "unread",
            Self::Read => "read",
            Self::Discarded => "discarded",
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Header {
    pub recipient: String,
    pub id: String,
    pub sender: String,
    pub subject: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Watch {
    pub recipient: String,
}

impl Watch {
    pub fn validate(&self) -> OperationResult<()> {
        validate_recipient(&self.recipient).map_err(OperationError::Invalid)
    }
}

pub type WatchEvent = super::watch::Change<Header>;

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    Invalid,
    NotFound,
    Storage,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Failure {
    pub kind: ErrorKind,
    pub message: String,
}

#[derive(Debug)]
pub enum OperationError {
    Invalid(anyhow::Error),
    NotFound(String),
    Storage(anyhow::Error),
}

impl fmt::Display for OperationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(error) | Self::Storage(error) => write!(f, "{error:#}"),
            Self::NotFound(detail) => f.write_str(detail),
        }
    }
}

impl std::error::Error for OperationError {}

type OperationResult<T> = Result<T, OperationError>;

/// A server-side store bound to one configured database. Request data never
/// selects a storage path. Each operation uses the same SQLite rules as the CLI.
pub struct SqliteStore(sqlite::Sqlite);

impl SqliteStore {
    pub fn new(path: PathBuf) -> OperationResult<Self> {
        if !path.is_absolute() || path.file_name().is_none() || path.is_dir() {
            return Err(OperationError::Invalid(anyhow::anyhow!(
                "AgentMail SQLite path must be an absolute filename"
            )));
        }
        Ok(Self(sqlite::Sqlite(path)))
    }

    pub fn deliver(&self, request: Deliver) -> OperationResult<()> {
        validate_deliver(&request).map_err(OperationError::Invalid)?;
        self.0
            .deliver(&request.recipient, &request.message)
            .map_err(OperationError::Storage)
    }

    pub fn scan(&self, request: Scan) -> OperationResult<Vec<Header>> {
        if let Some(recipient) = &request.recipient {
            validate_recipient(recipient).map_err(OperationError::Invalid)?;
        }
        self.0
            .unread_headers(request.recipient.as_deref())
            .map_err(OperationError::Storage)
    }

    pub fn read(&self, request: Read) -> OperationResult<String> {
        validate_id(&request.id).map_err(OperationError::Invalid)?;
        self.0.read(&request.id, request.peek).map_err(|err| {
            if err.is::<sqlite::MissingMessage>() {
                OperationError::NotFound(err.to_string())
            } else {
                OperationError::Storage(err)
            }
        })
    }

    pub fn discard(&self, request: Discard) -> OperationResult<()> {
        validate_id(&request.id).map_err(OperationError::Invalid)?;
        self.0.discard(&request.id).map_err(OperationError::Storage)
    }

    pub fn receipt(&self, request: Receipt) -> OperationResult<Option<ReceiptState>> {
        validate_id(&request.id).map_err(OperationError::Invalid)?;
        self.0
            .status(&request.id)
            .map_err(OperationError::Storage)?
            .map(|(recipient, state)| {
                let state = match state {
                    "unread" => State::Unread,
                    "read" => State::Read,
                    "discarded" => State::Discarded,
                    _ => return Err(OperationError::Storage(anyhow::anyhow!("invalid state"))),
                };
                Ok(ReceiptState { recipient, state })
            })
            .transpose()
    }

    /// Blocking, native SQLite watch. Emits a full snapshot first, followed by
    /// header-only diffs. Either callback can return false to stop. The service
    /// should tie cancellation to the response lifetime and bound event buffering.
    pub fn watch(
        &self,
        request: Watch,
        mut keep_running: impl FnMut() -> bool,
        mut emit: impl FnMut(WatchEvent) -> bool,
    ) -> OperationResult<()> {
        request.validate()?;
        self.0
            .watch_headers(&request.recipient, Some(&mut keep_running), |event| {
                Ok(emit(event))
            })
            .map_err(OperationError::Storage)
    }
}

fn validate_recipient(recipient: &str) -> Result<()> {
    validate_component(recipient, "recipient identifier")
}

fn validate_id(id: &str) -> Result<()> {
    ensure!(Ulid::from_string(id).is_ok(), "invalid message ID: {id:?}");
    Ok(())
}

fn validate_deliver(request: &Deliver) -> Result<()> {
    validate_recipient(&request.recipient)?;
    let message = &request.message;
    validate_id(&message.id)?;
    validate_header("From", &message.sender)?;
    validate_header("To", &message.to)?;
    validate_optional_header("Reply-To", message.reply_to.as_deref())?;
    validate_header("Subject", &message.subject)?;
    validate_optional_header("In-Reply-To", message.in_reply_to.as_deref())?;
    validate_header("Date", &message.date)?;
    chrono::DateTime::parse_from_rfc3339(&message.date)?;
    Ok(())
}
