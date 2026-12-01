use std::borrow::Cow;
use std::fs::{self, File};
use std::io::{BufRead as _, BufReader};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::value::RawValue;
use uuid::Uuid;
use walkdir::WalkDir;

#[derive(Debug, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum EventKind {
    EventMsg,
    #[serde(other)]
    Other,
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PayloadKind {
    TaskStarted,
    TaskComplete,
    TurnAborted,
    ItemCompleted,
    #[serde(other)]
    Other,
}

impl PayloadKind {
    pub(crate) fn ends_turn(&self) -> bool {
        matches!(self, Self::TaskComplete | Self::TurnAborted)
    }
}

#[derive(Debug, Deserialize, PartialEq)]
pub(crate) enum ItemKind {
    SubAgentActivity,
    #[serde(other)]
    Other,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Activity {
    Started,
    Completed,
    Failed,
    Interrupted,
    Cancelled,
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
pub(crate) struct Event<'a> {
    #[serde(rename = "type")]
    pub(crate) kind: Option<EventKind>,
    pub(crate) payload: Option<Payload<'a>>,
    #[serde(borrow)]
    pub(crate) timestamp: Option<&'a RawValue>,
}

#[derive(Deserialize)]
pub(crate) struct Payload<'a> {
    #[serde(rename = "type")]
    pub(crate) kind: Option<PayloadKind>,
    #[serde(borrow)]
    pub(crate) turn_id: Option<Cow<'a, str>>,
    #[serde(borrow)]
    pub(crate) item: Option<&'a RawValue>,
}

#[derive(Deserialize)]
pub(crate) struct AgentItem<'a> {
    #[serde(rename = "type")]
    pub(crate) item_type: Option<ItemKind>,
    pub(crate) kind: Option<Activity>,
    #[serde(borrow)]
    pub(crate) agent_path: Option<Cow<'a, str>>,
    #[serde(borrow)]
    pub(crate) agent_thread_id: Option<Cow<'a, str>>,
}

pub(crate) struct Transcript {
    reader: BufReader<File>,
    record: Vec<u8>,
}

impl Transcript {
    pub(crate) fn open(path: &Path) -> Result<Self> {
        Ok(Self {
            reader: BufReader::with_capacity(64 * 1024, File::open(path)?),
            record: Vec::new(),
        })
    }

    pub(crate) fn next(&mut self) -> Result<Option<Event<'_>>> {
        if self.record.last() == Some(&b'\n') {
            self.record.clear();
        }
        self.reader.read_until(b'\n', &mut self.record)?;
        if self.record.last() == Some(&b'\n') {
            return Ok(Some(
                serde_json::from_slice(&self.record).context("Parsing Codex transcript record")?,
            ));
        }
        Ok(None)
    }

    pub(crate) fn arm(&mut self) -> Result<String> {
        let mut turn = None;
        while let Some(event) = self.next()? {
            let Some(payload) = event.payload else {
                continue;
            };
            if event.kind == Some(EventKind::EventMsg)
                && payload.kind == Some(PayloadKind::TaskStarted)
            {
                turn = payload.turn_id.map(Cow::into_owned);
            } else if payload.turn_id.as_deref() == turn.as_deref()
                && payload.kind.as_ref().is_some_and(PayloadKind::ends_turn)
            {
                turn = None;
            }
        }
        turn.filter(|turn| !turn.is_empty())
            .context("No active Codex turn was found in this chat's transcript.")
    }
}

pub(crate) struct Sessions {
    root: PathBuf,
    pub(crate) transcript: PathBuf,
}

impl Sessions {
    pub(crate) fn locate(root: PathBuf, thread: Uuid) -> Result<Self> {
        let suffix = format!("-{thread}.jsonl");
        let mut candidates = paths(&root, &suffix);
        let transcript = candidates
            .next()
            .context("No transcript found for this chat.")?;
        ensure!(
            candidates.next().is_none(),
            "Multiple transcripts found for this chat."
        );
        drop(candidates);
        Ok(Self { root, transcript })
    }

    pub(crate) fn nickname(&self, child: &str) -> Option<String> {
        let uuid = Uuid::parse_str(child).ok()?;
        let suffix = format!("-{uuid}.jsonl");
        let sibling = self.transcript.parent().and_then(|directory| {
            fs::read_dir(directory)
                .ok()?
                .filter_map(Result::ok)
                .find(|entry| matches_file(&entry.path(), &suffix))
                .map(|entry| entry.path())
        });
        let path = sibling.or_else(|| paths(&self.root, &suffix).next())?;
        let mut line = String::new();
        BufReader::new(File::open(path).ok()?)
            .read_line(&mut line)
            .ok()?;
        #[derive(Deserialize)]
        struct Meta {
            #[serde(rename = "type")]
            kind: String,
            payload: Option<MetaPayload>,
        }
        #[derive(Deserialize)]
        struct MetaPayload {
            agent_nickname: Option<String>,
        }
        let meta: Meta = serde_json::from_str(&line).ok()?;
        if meta.kind != "session_meta" {
            return None;
        }
        let name = meta.payload?.agent_nickname?;
        let name = name.trim();
        (!name.is_empty()).then(|| name.chars().take(80).collect())
    }
}

fn paths<'a>(root: &Path, suffix: &'a str) -> impl Iterator<Item = PathBuf> + 'a {
    WalkDir::new(root)
        .into_iter()
        .filter_map(Result::ok)
        .filter(move |entry| matches_file(entry.path(), suffix))
        .map(walkdir::DirEntry::into_path)
}

fn matches_file(path: &Path, suffix: &str) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.ends_with(suffix) && path.is_file())
}
