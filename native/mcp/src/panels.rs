use std::collections::{HashMap, HashSet};
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use chrono::{SecondsFormat, Utc};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::tools::{ReadArgs, ReleaseArgs, Run};

pub(crate) struct Panels {
    root: PathBuf,
    observations: HashMap<String, String>,
    released: HashSet<PanelIdentity>,
}

#[derive(Eq, Hash, PartialEq)]
struct PanelIdentity {
    thread_id: String,
    panel_key: String,
    panel_id: String,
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
    pub(crate) fn new(root: PathBuf) -> Self {
        Self {
            root,
            observations: HashMap::new(),
            released: HashSet::new(),
        }
    }

    pub(crate) fn directory(&self, run: &Run) -> PathBuf {
        self.root.join(&run.thread_id)
    }

    pub(crate) fn open(&self, run: &Run) -> io::Result<Value> {
        let path = self.directory(run);
        let viewer = read_viewer(&path, run)?;
        let snapshot = read_main(&path)?;
        let mut panel = json!({"threadId": run.thread_id, "viewerUrl": run.viewer_url});
        if let Some(key) = viewer.get("panelKey") {
            panel["panelKey"] = key.clone();
        }
        panel["panelId"] = json!(Uuid::new_v4().to_string());
        Ok(json!({
            "content": [{"type": "text", "text": "WorkFlow를 표시할 준비가 됐습니다."}],
            "_meta": {"run": panel, "main": snapshot.main, "version": snapshot.version},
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
        if !self.is_released(&run) {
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
        match fs::remove_file(path.join("panel-presence").join(&panel_id)) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        self.observations.remove(&panel_id);
        self.released.insert(PanelIdentity {
            thread_id,
            panel_key,
            panel_id,
        });
        Ok(json!({"content": []}))
    }

    pub(crate) fn snapshot(&self, run: &Run) -> io::Result<Snapshot> {
        let path = self.directory(run);
        read_viewer(&path, run)?;
        read_main(&path)
    }

    fn is_released(&self, run: &Run) -> bool {
        match (&run.panel_key, &run.panel_id) {
            (Some(panel_key), Some(panel_id)) => self.released.contains(&PanelIdentity {
                thread_id: run.thread_id.clone(),
                panel_key: panel_key.clone(),
                panel_id: panel_id.clone(),
            }),
            _ => false,
        }
    }

    fn record(&mut self, path: &Path, run: &Run, observed: Value) -> io::Result<()> {
        if run.panel_key.is_some()
            && observed.get("mode").and_then(Value::as_str) == Some("fullscreen")
            && let Some(id) = &run.panel_id
        {
            let presence = path.join("panel-presence");
            let mut builder = DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            builder.mode(0o700);
            builder.create(&presence)?;
            let mut options = OpenOptions::new();
            options.write(true).create(true).truncate(true);
            #[cfg(unix)]
            options.mode(0o600);
            options.open(presence.join(id))?;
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

impl Snapshot {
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

fn read_main(path: &Path) -> io::Result<Snapshot> {
    let bytes = fs::read(path.join("workflow.html"))?;
    let html = String::from_utf8_lossy(&bytes);
    let main = html
        .find("<main>")
        .and_then(|start| html.get(start..))
        .and_then(|tail| {
            tail.find("</main>")
                .and_then(|end| tail.get(..end + "</main>".len()))
        })
        .filter(|main| main.len() <= 1024 * 1024)
        .ok_or_else(|| io::Error::other("Invalid workflow snapshot."))?;
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut version = String::with_capacity(64);
    for byte in Sha256::digest(main) {
        version.push(char::from(HEX[usize::from(byte >> 4)]));
        version.push(char::from(HEX[usize::from(byte & 0xf)]));
    }
    Ok(Snapshot {
        main: main.to_owned(),
        version,
    })
}
