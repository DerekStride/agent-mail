use super::*;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use std::time::Duration;

pub(super) struct Sqlite(pub PathBuf);

const SCHEMA: &str = "
CREATE TABLE messages (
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
CREATE INDEX unread ON messages(recipient,id) WHERE NOT is_read AND NOT discarded;
PRAGMA application_id = 1095582028;
PRAGMA user_version = 1;
";

impl Sqlite {
    fn connect(&self) -> Result<Connection> {
        fs::create_dir_all(self.0.parent().unwrap())?;
        let mut db = Connection::open_with_flags(
            &self.0,
            rusqlite::OpenFlags::default() | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .with_context(|| format!("opening {}", self.0.display()))?;
        db.busy_timeout(Duration::from_secs(5))?;
        // Only first use needs a write lock. Recheck after racing another initializer.
        if !Self::initialized(&db)? {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if !Self::initialized(&tx)? {
                tx.execute_batch(SCHEMA)?;
            }
            tx.commit()?;
        }
        Ok(db)
    }

    fn initialized(db: &Connection) -> Result<bool> {
        let info = db.query_row(
            "SELECT application_id, user_version, EXISTS(SELECT 1 FROM sqlite_schema)
             FROM pragma_application_id, pragma_user_version",
            [],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, bool>(2)?,
                ))
            },
        )?;
        match info {
            (1095582028, 1, true) => Ok(true),
            (0, 0, false) => Ok(false),
            _ => bail!("unrecognized agent-mail database or unsupported schema version"),
        }
    }
}

impl MailStore for Sqlite {
    fn address(&self, recipient: &str) -> String {
        format!("sqlite:{}#{}", self.0.display(), recipient)
    }

    fn deliver(&self, recipient: &str, msg: &Message) -> Result<()> {
        self.connect()?.execute(
            "INSERT INTO messages(id,recipient,sender,display_to,reply_to,sent_at,in_reply_to,subject,body)
             VALUES (?,?,?,?,?,?,?,?,?)",
            params![
                msg.id, recipient, msg.sender, msg.to, msg.reply_to, msg.date,
                msg.in_reply_to, msg.subject, msg.body
            ],
        )?;
        Ok(())
    }

    fn unread(&self, recipient: Option<&str>) -> Result<Vec<ScanEntry>> {
        let db = self.connect()?;
        let mut stmt = db.prepare(
            "SELECT recipient,id,sender,subject FROM messages
            WHERE NOT is_read AND NOT discarded AND (?1 IS NULL OR recipient=?1)
            ORDER BY recipient,id",
        )?;
        let rows = stmt.query_map([recipient], |r| {
            Ok(ScanEntry {
                mailbox: self.address(&r.get::<_, String>(0)?),
                id: r.get(1)?,
                sender: r.get(2)?,
                subject: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn read(&self, id: &str, peek: bool) -> Result<String> {
        let mut db = self.connect()?;
        let tx = db.transaction_with_behavior(if peek {
            TransactionBehavior::Deferred
        } else {
            TransactionBehavior::Immediate
        })?;
        let msg = tx
            .query_row(
                "SELECT sender,display_to,reply_to,sent_at,in_reply_to,subject,body
            FROM messages WHERE id=? AND NOT discarded",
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
            .with_context(|| format!("no message with ID '{id}'"))?;
        if !peek {
            tx.execute(
                "UPDATE messages SET is_read=1 WHERE id=? AND NOT is_read",
                [id],
            )?;
        }
        tx.commit()?;
        Ok(msg.render())
    }

    fn discard(&self, id: &str) -> Result<()> {
        self.connect()?.execute(
            "UPDATE messages SET discarded=1 WHERE id=? AND NOT discarded",
            [id],
        )?;
        Ok(())
    }

    fn status(&self, id: &str) -> Result<Option<(String, &'static str)>> {
        Ok(self
            .connect()?
            .query_row(
                "SELECT recipient,is_read,discarded FROM messages WHERE id=?",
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
