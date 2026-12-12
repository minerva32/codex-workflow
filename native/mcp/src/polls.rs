use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant, SystemTime};

use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use serde_json::Value;

use crate::panels::Panels;
use crate::tools::{self, Run};

const WAIT: Duration = Duration::from_millis(6500);
const TRANSCRIPT_PROBE: Duration = Duration::from_millis(250);

pub(crate) struct Polls {
    watchers: HashMap<PathBuf, RegisteredWatcher>,
    generation: u64,
    pending: Vec<Pending>,
    events: Sender<crate::Event>,
    probe_at: Instant,
}

struct RegisteredWatcher {
    _watcher: RecommendedWatcher,
    generation: u64,
}

pub(crate) struct Change {
    path: PathBuf,
    generation: u64,
}

struct Pending {
    id: Value,
    run: Run,
    after: String,
    path: PathBuf,
    deadline: Instant,
    transcript: Option<PathBuf>,
    stamp: Option<FileStamp>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    modified: SystemTime,
    length: u64,
    #[cfg(unix)]
    inode: u64,
}

fn file_stamp(path: &Path) -> Option<FileStamp> {
    let metadata = fs::metadata(path).ok()?;
    Some(FileStamp {
        modified: metadata.modified().ok()?,
        length: metadata.len(),
        #[cfg(unix)]
        inode: metadata.ino(),
    })
}

impl Pending {
    fn transcript_changed(
        &mut self,
        panels: &Panels,
        missing: &mut HashSet<String>,
        stamps: Option<&mut HashMap<OsString, Option<FileStamp>>>,
    ) -> bool {
        if self.transcript.is_none() && !missing.contains(&self.run.thread_id) {
            self.transcript = panels.transcript_path(&self.run);
            if self.transcript.is_none() {
                missing.insert(self.run.thread_id.clone());
            }
        }
        let stamp = self.transcript.as_deref().and_then(|path| match stamps {
            Some(stamps) => match stamps.get(path.as_os_str()) {
                Some(stamp) => *stamp,
                None => {
                    let stamp = file_stamp(path);
                    stamps.insert(path.as_os_str().to_owned(), stamp);
                    stamp
                }
            },
            None => file_stamp(path),
        });
        if stamp == self.stamp {
            return false;
        }
        self.stamp = stamp;
        true
    }
}

impl Polls {
    pub(crate) fn new(events: Sender<crate::Event>) -> Self {
        Self {
            watchers: HashMap::new(),
            generation: 0,
            pending: Vec::new(),
            events,
            probe_at: Instant::now() + TRANSCRIPT_PROBE,
        }
    }

    pub(crate) fn start(
        &mut self,
        id: Value,
        wait: (Run, String),
        panels: &Panels,
    ) -> Option<(Value, Value)> {
        let (run, after) = wait;
        let path = panels.directory(&run);
        if let Err(error) = self.watch(&path) {
            return Some((id, tools::error(error)));
        }
        // Probe for attachment or metadata changes during an open poll.
        let transcript = panels.transcript_path(&run);
        let stamp = transcript.as_deref().and_then(file_stamp);
        // Register before rereading so an atomic rename between the first read and wait is observed.
        match panels.snapshot(&run) {
            Ok(snapshot) if !snapshot.changed(&after) => {
                self.pending.push(Pending {
                    id,
                    run,
                    after,
                    path,
                    deadline: Instant::now() + WAIT,
                    transcript,
                    stamp,
                });
                None
            }
            snapshot => {
                self.drop_if_idle(&path);
                Some((id, result(snapshot, &after)))
            }
        }
    }

    pub(crate) fn next_timeout(&self) -> Option<Duration> {
        self.pending
            .iter()
            .map(|poll| poll.deadline)
            .min()
            .map(|deadline| {
                deadline
                    .min(self.probe_at)
                    .saturating_duration_since(Instant::now())
            })
    }

    pub(crate) fn cancel(&mut self, id: &Value) {
        if let Some(index) = self.pending.iter().position(|poll| &poll.id == id) {
            let pending = self.pending.swap_remove(index);
            self.drop_if_idle(&pending.path);
        }
    }

    pub(crate) fn complete(
        &mut self,
        changed: Option<&Change>,
        panels: &Panels,
    ) -> Vec<(Value, Value)> {
        let changed_path = changed.and_then(|change| {
            let watcher = self.watchers.get(&change.path)?;
            (watcher.generation == change.generation).then_some(&change.path)
        });
        let now = Instant::now();
        let probe = now >= self.probe_at;
        if probe {
            self.probe_at = now + TRANSCRIPT_PROBE;
        }
        let mut completed = Vec::new();
        let mut missing = HashSet::new();
        // A shared transcript has the same thread suffix and watched panel directory.
        let mut stamps = (probe && self.pending.len() > self.watchers.len()).then(HashMap::new);
        let mut index = 0;
        while let Some(poll) = self.pending.get_mut(index) {
            if changed_path == Some(&poll.path)
                || poll.deadline <= now
                || (probe && poll.transcript_changed(panels, &mut missing, stamps.as_mut()))
            {
                let snapshot = panels.snapshot(&poll.run);
                if poll.deadline > now
                    && snapshot
                        .as_ref()
                        .is_ok_and(|snapshot| !snapshot.changed(&poll.after))
                {
                    index += 1;
                    continue;
                }
                let poll = self.pending.swap_remove(index);
                let value = result(snapshot, &poll.after);
                self.drop_if_idle(&poll.path);
                completed.push((poll.id, value));
            } else {
                index += 1;
            }
        }
        completed
    }

    fn watch(&mut self, path: &Path) -> notify::Result<()> {
        if self.watchers.contains_key(path) {
            return Ok(());
        }
        let sender = self.events.clone();
        let watched = path.to_path_buf();
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let mut watcher =
            notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                let relevant = event.map_or(true, |event| {
                    event.need_rescan()
                        || event.paths.iter().any(|path| {
                            path.file_name().is_some_and(|name| {
                                name == "viewer.json" || name == "workflow.html"
                            })
                        })
                });
                if relevant
                    && sender
                        .send(crate::Event::Changed(Change {
                            path: watched.clone(),
                            generation,
                        }))
                        .is_err()
                {
                    // The stdio connection has closed.
                }
            })?;
        watcher.watch(path, RecursiveMode::NonRecursive)?;
        self.watchers.insert(
            path.to_path_buf(),
            RegisteredWatcher {
                _watcher: watcher,
                generation,
            },
        );
        Ok(())
    }

    fn drop_if_idle(&mut self, path: &Path) {
        if !self.pending.iter().any(|poll| poll.path == path) {
            self.watchers.remove(path);
        }
    }
}

fn result(snapshot: std::io::Result<crate::panels::Snapshot>, after: &str) -> Value {
    match snapshot {
        Ok(snapshot) => snapshot.after(after),
        Err(error) => tools::error(error),
    }
}
