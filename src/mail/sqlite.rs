use super::*;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use std::time::Duration;

pub(super) struct Sqlite(pub PathBuf);

#[derive(Debug)]
pub(super) struct MissingMessage(pub String);

impl std::fmt::Display for MissingMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "no message with ID '{}'", self.0)
    }
}

impl std::error::Error for MissingMessage {}

const SCHEMA: &str = "
CREATE TABLE agent_mail_messages (
    id TEXT PRIMARY KEY NOT NULL,
    recipient TEXT NOT NULL,
    sender TEXT NOT NULL,
    display_to TEXT NOT NULL,
    reply_to TEXT,
    sent_at TEXT NOT NULL,
    in_reply_to TEXT,
    subject TEXT NOT NULL,
    body TEXT NOT NULL,
    is_read INTEGER NOT NULL DEFAULT 0,
    discarded INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX agent_mail_unread ON agent_mail_messages(recipient,id) WHERE NOT is_read AND NOT discarded;
INSERT INTO agent_tools_schema_versions(tool,version) VALUES ('agent-mail',1);
";

const APPLICATION_ID: i64 = 0x4147544C;
const TIMEOUT: Duration = Duration::from_secs(15);

impl Sqlite {
    fn headers(&self, db: &mut Connection, recipient: Option<&str>) -> Result<Vec<http::Header>> {
        let tx = Self::operation(db, TransactionBehavior::Deferred)?;
        let mut stmt = tx.prepare(
            "SELECT recipient,id,sender,subject FROM agent_mail_messages
            WHERE NOT is_read AND NOT discarded AND (?1 IS NULL OR recipient=?1)
            ORDER BY recipient,id",
        )?;
        let rows = stmt.query_map([recipient], |r| {
            Ok(http::Header {
                recipient: r.get(0)?,
                id: r.get(1)?,
                sender: r.get(2)?,
                subject: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub(super) fn unread_headers(&self, recipient: Option<&str>) -> Result<Vec<http::Header>> {
        self.headers(&mut self.connect()?, recipient)
    }

    pub(super) fn watch_headers(
        &self,
        recipient: &str,
        keep_running: Option<&mut dyn FnMut() -> bool>,
        emit: impl FnMut(http::WatchEvent) -> Result<bool>,
    ) -> Result<()> {
        watch::stream_changes(
            || {
                // Keep one connection open. Closing the last reader can checkpoint
                // and unlink the WAL, generating another event for our own scan.
                let mut db = self.connect()?;
                let file = self.0.canonicalize()?;
                Ok((watch::Target::database(file)?, move || {
                    self.headers(&mut db, Some(recipient))
                }))
            },
            |header| &header.id,
            keep_running,
            emit,
        )
    }

    fn connect(&self) -> Result<Connection> {
        let parent = self.0.parent().context("missing database parent")?;
        let name = self.0.file_name().context("missing SQLite filename")?;
        fs::create_dir_all(parent)?;
        // Resolve ancestor aliases such as macOS /var, never the final component.
        let path = parent.canonicalize()?.join(name);
        if path.is_symlink() {
            bail!("SQLite filename must not be a symlink: {}", path.display());
        }
        use rusqlite::OpenFlags as Flags;
        let mut db = Connection::open_with_flags(
            &path,
            Flags::SQLITE_OPEN_READ_WRITE | Flags::SQLITE_OPEN_CREATE | Flags::SQLITE_OPEN_NOFOLLOW,
        )
        .with_context(|| format!("opening {}", self.0.display()))?;
        db.busy_timeout(TIMEOUT)?;
        db.pragma_update(None, "foreign_keys", true)?;
        // A read snapshot avoids taking the shared writer lock for routine scans.
        let ready = {
            let tx = db.transaction()?;
            Self::version(&tx)?.is_some()
        };
        if !ready {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            // A concurrent component may have initialized the file while we waited.
            if Self::version(&tx)?.is_none() {
                if tx.pragma_query_value(None, "application_id", |r| r.get::<_, i64>(0))? == 0 {
                    // Check only after the locked recheck: a peer may have just
                    // committed the first pages and tagged this file.
                    anyhow::ensure!(
                        fs::symlink_metadata(&path)?.len() == 0,
                        "unrecognized allocated database; use a new database"
                    );
                    tx.pragma_update(None, "application_id", APPLICATION_ID)?;
                }
                tx.execute_batch("CREATE TABLE IF NOT EXISTS agent_tools_schema_versions (tool TEXT PRIMARY KEY NOT NULL, version INTEGER NOT NULL CHECK (version >= 1));")?;
                tx.execute_batch(SCHEMA)?;
            }
            tx.commit()?;
        }
        // A simultaneous journal mode change can return BUSY without calling the busy handler.
        let start = std::time::Instant::now();
        loop {
            match db.query_row("PRAGMA journal_mode=WAL", [], |r| r.get::<_, String>(0)) {
                Ok(mode) if mode == "wal" => break,
                Err(e)
                    if e.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy)
                        && start.elapsed() < TIMEOUT =>
                {
                    std::thread::sleep(Duration::from_millis(20))
                }
                Ok(mode) => bail!("SQLite WAL required, got {mode}"),
                Err(e) => return Err(e.into()),
            }
        }
        Ok(db)
    }

    // Pin validation and the operation to one snapshot. Writers must wait for
    // any in-flight migration before reading the component version.
    fn operation(
        db: &mut Connection,
        behavior: TransactionBehavior,
    ) -> Result<rusqlite::Transaction<'_>> {
        let tx = db.transaction_with_behavior(behavior)?;
        Self::version(&tx)?.context("missing agent-mail schema version")?;
        Ok(tx)
    }

    fn version(db: &Connection) -> Result<Option<i64>> {
        let app: i64 = db.pragma_query_value(None, "application_id", |r| r.get(0))?;
        let global: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
        let empty: bool =
            db.query_row("SELECT NOT EXISTS(SELECT 1 FROM sqlite_schema)", [], |r| {
                r.get(0)
            })?;
        if global != 0 || !(app == APPLICATION_ID || (app == 0 && empty)) {
            bail!("unrecognized or experimental database; use a new database or export/import deliberately");
        }
        let has_versions: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema
             WHERE type='table' AND name='agent_tools_schema_versions')",
            [],
            |r| r.get(0),
        )?;
        if !has_versions {
            return Ok(None);
        }
        let version = db
            .query_row(
                "SELECT version FROM agent_tools_schema_versions WHERE tool='agent-mail'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .optional()?;
        if let Some(v) = version {
            anyhow::ensure!(v == 1, "unsupported agent-mail schema version {v}");
        }
        Ok(version)
    }
}

impl MailStore for Sqlite {
    fn address(&self, recipient: &str) -> String {
        format!("sqlite:{}#{}", self.0.display(), recipient)
    }

    fn deliver(&self, recipient: &str, msg: &Message) -> Result<()> {
        let mut db = self.connect()?;
        let tx = Self::operation(&mut db, TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO agent_mail_messages(id,recipient,sender,display_to,reply_to,sent_at,in_reply_to,subject,body)
             VALUES (?,?,?,?,?,?,?,?,?)",
            params![
                msg.id, recipient, msg.sender, msg.to, msg.reply_to, msg.date,
                msg.in_reply_to, msg.subject, msg.body
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    fn unread(&self, recipient: Option<&str>) -> Result<Vec<ScanEntry>> {
        Ok(self
            .unread_headers(recipient)?
            .into_iter()
            .map(|header| ScanEntry::from_header(self, header))
            .collect())
    }

    fn watch(&self, recipient: &str) -> Result<()> {
        let mut output = io::stdout().lock();
        self.watch_headers(recipient, None, |change| {
            watch::write_change(&mut output, &ScanEntry::from_event(self, change))?;
            Ok(true)
        })
    }

    fn read(&self, id: &str, peek: bool) -> Result<String> {
        let mut db = self.connect()?;
        let tx = Self::operation(
            &mut db,
            if peek {
                TransactionBehavior::Deferred
            } else {
                TransactionBehavior::Immediate
            },
        )?;
        let msg = tx
            .query_row(
                "SELECT sender,display_to,reply_to,sent_at,in_reply_to,subject,body
            FROM agent_mail_messages WHERE id=? AND NOT discarded",
                [id],
                |r| {
                    Ok(Message {
                        id: id.to_string(),
                        sender: r.get(0)?,
                        to: r.get(1)?,
                        reply_to: r.get(2)?,
                        date: r.get(3)?,
                        in_reply_to: r.get(4)?,
                        subject: r.get(5)?,
                        body: r.get(6)?,
                    })
                },
            )
            .optional()?
            .ok_or_else(|| MissingMessage(id.to_owned()))?;
        if !peek {
            tx.execute(
                "UPDATE agent_mail_messages SET is_read=1 WHERE id=? AND NOT is_read",
                [id],
            )?;
        }
        tx.commit()?;
        Ok(msg.render())
    }

    fn discard(&self, id: &str) -> Result<()> {
        let mut db = self.connect()?;
        let tx = Self::operation(&mut db, TransactionBehavior::Immediate)?;
        tx.execute(
            "UPDATE agent_mail_messages SET discarded=1 WHERE id=? AND NOT discarded",
            [id],
        )?;
        tx.commit()?;
        Ok(())
    }

    fn status(&self, id: &str) -> Result<Option<(String, &'static str)>> {
        let mut db = self.connect()?;
        let tx = Self::operation(&mut db, TransactionBehavior::Deferred)?;
        Ok(tx
            .query_row(
                "SELECT recipient,is_read,discarded FROM agent_mail_messages WHERE id=?",
                [id],
                |r| {
                    let state = if r.get(2)? {
                        "discarded"
                    } else if r.get(1)? {
                        "read"
                    } else {
                        "unread"
                    };
                    Ok((r.get(0)?, state))
                },
            )
            .optional()?)
    }
}
