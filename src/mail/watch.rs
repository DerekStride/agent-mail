use super::*;
use notify::{Event, EventKind, RecursiveMode, Watcher};
use std::{
    collections::BTreeSet,
    io::Write,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    time::Duration,
};

#[derive(Serialize)]
struct Change {
    reset: bool,
    added: Vec<ScanEntry>,
    removed: Vec<String>,
}

#[derive(Default)]
struct Subscription {
    known: Option<BTreeSet<String>>,
}

impl Subscription {
    fn reconcile(&mut self, entries: Vec<ScanEntry>) -> Option<Change> {
        let mut current = BTreeSet::new();
        let reset = self.known.is_none();
        let previous = self.known.get_or_insert_default();
        let added: Vec<_> = entries
            .into_iter()
            .filter(|entry| current.insert(entry.id.clone()) && !previous.contains(&entry.id))
            .collect();
        let removed: Vec<_> = previous.difference(&current).cloned().collect();
        *previous = current;
        (reset || !added.is_empty() || !removed.is_empty()).then_some(Change {
            reset,
            added,
            removed,
        })
    }
}

pub(super) struct Target {
    dir: PathBuf,
    database_files: Option<[PathBuf; 2]>,
}

#[derive(Debug, PartialEq)]
enum Hint {
    Ignore,
    Reconcile,
    Rebuild,
}

impl Target {
    pub(super) fn inbox(dir: PathBuf) -> Self {
        Self {
            dir,
            database_files: None,
        }
    }

    pub(super) fn database(file: PathBuf) -> Result<Self> {
        let dir = file.parent().context("missing database parent")?.to_owned();
        let mut wal = file.as_os_str().to_owned();
        wal.push("-wal");
        Ok(Self {
            dir,
            database_files: Some([file, PathBuf::from(wal)]),
        })
    }

    fn hint(&self, result: notify::Result<Event>) -> Hint {
        let event = match result {
            Err(error) => {
                eprintln!("agent-mail: watch error: {error}");
                return Hint::Rebuild;
            }
            Ok(event) => event,
        };
        if event.need_rescan() {
            return Hint::Rebuild;
        }
        if matches!(event.kind, EventKind::Access(_)) {
            return Hint::Ignore;
        }
        if event.paths.contains(&self.dir) {
            return Hint::Rebuild;
        }
        if let Some(files) = &self.database_files {
            if event.paths.contains(&files[0])
                && matches!(
                    event.kind,
                    EventKind::Remove(_) | EventKind::Modify(notify::event::ModifyKind::Name(_))
                )
            {
                return Hint::Rebuild;
            }
            if !event.paths.is_empty() && !event.paths.iter().any(|p| files.contains(p)) {
                return Hint::Ignore;
            }
        }
        Hint::Reconcile
    }
}

// Each subscription owns a fresh backend reader and a directory watch.
// Rebuild both after overflow or replacement, retaining the last good ID set.
pub(super) fn stream<F>(mut open: impl FnMut() -> Result<(Target, F)>) -> Result<()>
where
    F: FnMut() -> Result<Vec<ScanEntry>>,
{
    let mut subscription = Subscription::default();
    let mut output = io::stdout().lock();
    loop {
        let (target, mut unread) = open()?;
        let (tx, rx) = mpsc::sync_channel(1);
        let rebuild = Arc::new(AtomicBool::new(false));
        let invalid = rebuild.clone();
        let dir = target.dir.clone();
        let mode = if target.database_files.is_some() {
            RecursiveMode::NonRecursive
        } else {
            RecursiveMode::Recursive
        };
        let mut watcher = notify::recommended_watcher(move |result| {
            match target.hint(result) {
                Hint::Ignore => return,
                Hint::Rebuild => invalid.store(true, Ordering::Release),
                Hint::Reconcile => {}
            }
            // One queued hint covers any number of writes before the next snapshot.
            let _ = tx.try_send(());
        })?;
        watcher.watch(&dir, mode)?;
        loop {
            match unread() {
                Ok(entries) => {
                    if let Some(change) = subscription.reconcile(entries) {
                        serde_json::to_writer(&mut output, &change)?;
                        writeln!(output)?;
                        output.flush()?;
                    }
                }
                Err(error) => {
                    eprintln!("agent-mail: reconciling inbox: {error:#}");
                    std::thread::sleep(Duration::from_secs(1));
                    break;
                }
            }
            // Some platforms silently lose the watch when an ancestor is moved.
            // The deadline also bounds recovery when no further events arrive.
            if rx.recv_timeout(Duration::from_secs(300)).is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
            if rebuild.load(Ordering::Acquire) {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overflow_and_errors_override_database_filter() {
        let db = Target::database("/tmp/shared".into()).unwrap();
        let event = Event::new(EventKind::Any).add_path("/tmp/shared-shm".into());
        assert_eq!(db.hint(Ok(event.clone())), Hint::Ignore);
        assert_eq!(
            db.hint(Ok(event.set_flag(notify::event::Flag::Rescan))),
            Hint::Rebuild
        );
        assert_eq!(
            db.hint(Err(notify::Error::generic("overflow"))),
            Hint::Rebuild
        );
        let wal = Event::new(EventKind::Any).add_path("/tmp/shared-wal".into());
        assert_eq!(db.hint(Ok(wal)), Hint::Reconcile);
    }
}
