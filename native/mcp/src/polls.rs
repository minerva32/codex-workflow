use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use serde_json::Value;

use crate::panels::Panels;
use crate::tools::{self, Run};

const WAIT: Duration = Duration::from_millis(6500);

pub(crate) struct Polls {
    watchers: HashMap<PathBuf, RegisteredWatcher>,
    generation: u64,
    pending: Vec<Pending>,
    events: Sender<crate::Event>,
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
}

impl Polls {
    pub(crate) fn new(events: Sender<crate::Event>) -> Self {
        Self {
            watchers: HashMap::new(),
            generation: 0,
            pending: Vec::new(),
            events,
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
        // Register before rereading so an atomic rename between the first read and wait is observed.
        match panels.snapshot(&run) {
            Ok(snapshot) if !snapshot.changed(&after) => {
                self.pending.push(Pending {
                    id,
                    run,
                    after,
                    path,
                    deadline: Instant::now() + WAIT,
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
            .map(|deadline| deadline.saturating_duration_since(Instant::now()))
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
        let mut completed = Vec::new();
        let mut index = 0;
        while let Some(poll) = self.pending.get(index) {
            if changed_path == Some(&poll.path) || poll.deadline <= now {
                let poll = self.pending.swap_remove(index);
                let value = result(panels.snapshot(&poll.run), &poll.after);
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
                            path.file_name()
                                .and_then(|name| name.to_str())
                                .is_some_and(|name| matches!(name, "viewer.json" | "workflow.html"))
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
