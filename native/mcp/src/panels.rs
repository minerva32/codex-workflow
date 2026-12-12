use std::collections::HashMap;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Read as _, Seek, SeekFrom, Write};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use chrono::{SecondsFormat, Utc};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::tools::{ReadArgs, ReleaseArgs, Run};
use crate::turns::Turns;

pub(crate) struct Panels {
    root: PathBuf,
    observations: HashMap<String, String>,
    turns: Turns,
}

pub(crate) struct Snapshot {
    main: String,
    version: String,
}

pub(crate) enum Read {
    Ready(Value),
    Wait { run: Run, after: String },
}

impl Panels {
    pub(crate) fn new(root: PathBuf, sessions: PathBuf) -> Self {
        Self {
            root,
            observations: HashMap::new(),
            turns: Turns::new(sessions),
        }
    }

    pub(crate) fn directory(&self, run: &Run) -> PathBuf {
        self.root.join(&run.thread_id)
    }

    pub(crate) fn transcript_path(&self, run: &Run) -> Option<PathBuf> {
        self.turns.transcript_path(&run.thread_id)
    }

    pub(crate) fn open(&self, run: &Run, reopen: bool) -> io::Result<Value> {
        let path = self.directory(run);
        let viewer = read_viewer(&path, run)?;
        let snapshot = self.current_main(&path, &run.thread_id)?;
        if (!reopen && crate::panel_open::opened(&path)?)
            || (!crate::panel_open::remember(&path)? && !reopen)
        {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "This chat's WorkFlow tab has already been opened. Use reopen: true only if the user asks.",
            ));
        }
        let mut panel = json!({"threadId": run.thread_id, "viewerUrl": run.viewer_url});
        if let Some(key) = viewer.get("panelKey") {
            panel["panelKey"] = key.clone();
        }
        panel["panelId"] = json!(Uuid::new_v4().to_string());
        Ok(json!({
            "content": [{"type": "text", "text": "WorkFlow를 표시할 준비가 됐습니다."}],
            "_meta": {"run": panel, "main": snapshot.main, "version": snapshot.version,
                "build": env!("CARGO_PKG_VERSION"), "backend": "Rust MCP"},
        }))
    }

    pub(crate) fn read(&mut self, args: ReadArgs) -> io::Result<Read> {
        let ReadArgs {
            run,
            observed,
            after,
        } = args;
        let path = self.directory(&run);
        let snapshot = self.snapshot(&run)?;
        if !is_released(&path, &run) {
            self.record(&path, &run, observed)?;
        }
        match after {
            Some(after) if snapshot.version == after => Ok(Read::Wait { run, after }),
            _ => Ok(Read::Ready(snapshot.response())),
        }
    }

    pub(crate) fn release(&mut self, args: ReleaseArgs) -> io::Result<Value> {
        let ReleaseArgs {
            thread_id,
            viewer_url,
            panel_key,
            panel_id,
        } = args;
        let path = self.root.join(&thread_id);
        let run = Run {
            thread_id: thread_id.clone(),
            viewer_url,
            panel_key: Some(panel_key.clone()),
            panel_id: Some(panel_id.clone()),
        };
        read_viewer(&path, &run)?;
        let directory = path.join("panel-released");
        private_dir(&directory)?;
        // The key is in the filename so an empty marker is already authoritative.
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(false);
        #[cfg(unix)]
        options.mode(0o600);
        options.open(directory.join(format!("{panel_key}-{panel_id}")))?;
        remove_presence(&path, &panel_id)?;
        self.observations.remove(&panel_id);
        Ok(json!({"content": []}))
    }

    pub(crate) fn snapshot(&self, run: &Run) -> io::Result<Snapshot> {
        let path = self.directory(run);
        read_viewer(&path, run)?;
        self.current_main(&path, &run.thread_id)
    }

    fn current_main(&self, path: &Path, thread: &str) -> io::Result<Snapshot> {
        let (main, modified) = read_main(path)?;
        Ok(Snapshot::new(
            self.turns.render(thread, modified, &main).unwrap_or(main),
        ))
    }

    fn record(&mut self, path: &Path, run: &Run, mut observed: Value) -> io::Result<()> {
        if run.panel_key.is_some()
            && observed.get("mode").and_then(Value::as_str) == Some("fullscreen")
            && let Some(id) = &run.panel_id
        {
            let presence = path.join("panel-presence");
            private_dir(&presence)?;
            let mut options = OpenOptions::new();
            options.write(true).create(true).truncate(false);
            #[cfg(unix)]
            options.mode(0o600);
            let mut marker = options.open(presence.join(id))?;
            let nonempty = match marker.metadata() {
                Ok(metadata) => metadata.is_file() && metadata.len() != 0,
                // An ACL can let us write the marker while denying access to its attributes.
                Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                    match marker.seek(SeekFrom::End(0)) {
                        Ok(size) => size != 0,
                        Err(error) if error.kind() == io::ErrorKind::NotSeekable => false,
                        Err(error) => return Err(error),
                    }
                }
                Err(error) => return Err(error),
            };
            if nonempty {
                marker.set_len(0)?;
            }
            drop(marker);
            if is_released(path, run) {
                return remove_presence(path, id);
            }
        }
        for key in ["running", "moving", "settled"] {
            if let Some(steps) = observed.get_mut(key).and_then(Value::as_array_mut) {
                steps.truncate(500);
            }
        }
        let observer = run.panel_id.as_ref().unwrap_or(&run.viewer_url);
        let receipt = observed.to_string();
        if self.observations.get(observer) == Some(&receipt) {
            return Ok(());
        }
        let mut event = json!({"at": Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)});
        if let (Some(event), Value::Object(observed)) = (event.as_object_mut(), observed) {
            event.extend(observed);
        }
        let mut line = event.to_string();
        line.push('\n');
        let mut options = OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        options.mode(0o600);
        options
            .open(path.join("app-events.jsonl"))?
            .write_all(line.as_bytes())?;
        self.observations.insert(observer.clone(), receipt);
        Ok(())
    }
}

fn private_dir(path: &Path) -> io::Result<()> {
    let mut builder = DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    builder.mode(0o700);
    builder.create(path)
}

fn is_released(path: &Path, run: &Run) -> bool {
    match (&run.panel_key, &run.panel_id) {
        (Some(key), Some(id)) => path
            .join("panel-released")
            .join(format!("{key}-{id}"))
            .is_file(),
        _ => false,
    }
}

fn remove_presence(path: &Path, panel_id: &str) -> io::Result<()> {
    match fs::remove_file(path.join("panel-presence").join(panel_id)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

impl Snapshot {
    fn new(main: String) -> Self {
        let version = fingerprint(main.as_bytes());
        Self { main, version }
    }

    pub(crate) fn changed(&self, after: &str) -> bool {
        self.version != after
    }

    pub(crate) fn response(self) -> Value {
        json!({"content": [], "structuredContent": {"version": self.version, "main": self.main}})
    }

    pub(crate) fn after(mut self, after: &str) -> Value {
        if !self.changed(after) {
            self.main.clear();
        }
        self.response()
    }
}

pub(crate) fn fingerprint(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut digest = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        digest.push(char::from(HEX[usize::from(byte >> 4)]));
        digest.push(char::from(HEX[usize::from(byte & 0xf)]));
    }
    digest
}

fn read_viewer(path: &Path, run: &Run) -> io::Result<Value> {
    let raw = fs::read(path.join("viewer.json"))?;
    let viewer: Value = serde_json::from_slice(&raw)?;
    let current = match &run.panel_key {
        Some(key) => viewer.get("panelKey").and_then(Value::as_str) == Some(key),
        None => viewer.get("url").and_then(Value::as_str) == Some(&run.viewer_url),
    };
    if current {
        Ok(viewer)
    } else {
        Err(io::Error::other(
            "This workflow viewer is no longer current.",
        ))
    }
}

#[expect(
    clippy::expect_used,
    reason = "literal snapshot delimiters are valid patterns"
)]
fn read_main(path: &Path) -> io::Result<(String, SystemTime)> {
    use regex::bytes::Regex;
    use std::sync::LazyLock;

    static TAGS: LazyLock<[Regex; 2]> = LazyLock::new(|| {
        ["<main>", "</main>"].map(|tag| Regex::new(tag).expect("valid snapshot tag pattern"))
    });
    let mut file = fs::File::open(path.join("workflow.html"))?;
    let modified = file.metadata()?.modified()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    // The ASCII delimiters isolate the body's decoding from malformed bytes in the wrapper.
    let [open, close] = &*TAGS;
    let main = open
        .find(&bytes)
        .and_then(|start| {
            let tail = &bytes[start.start()..];
            close.find(tail).map(|end| &tail[..end.end()])
        })
        .map(String::from_utf8_lossy)
        .filter(|main| main.len() <= 1024 * 1024)
        .ok_or_else(|| io::Error::other("Invalid workflow snapshot."))?;
    Ok((main.into_owned(), modified))
}
