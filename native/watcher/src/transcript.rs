use std::borrow::Cow;
use std::fs::{self, File};
use std::io::{BufRead as _, BufReader, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::value::RawValue;
use uuid::Uuid;
use walkdir::WalkDir;

const TRANSCRIPT_BUFFER_SIZE: usize = 64 * 1024;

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

impl<'a> Event<'a> {
    pub(crate) fn parse(record: &'a [u8]) -> Option<Self> {
        match serde_json::from_slice(record) {
            Ok(event) => Some(event),
            Err(error) => {
                eprintln!(
                    "Skipping invalid Codex transcript record (column {}).",
                    error.column()
                );
                None
            }
        }
    }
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
            reader: BufReader::with_capacity(TRANSCRIPT_BUFFER_SIZE, File::open(path)?),
            record: Vec::new(),
        })
    }

    pub(crate) fn next_record(&mut self) -> Result<Option<&[u8]>> {
        if self.record.last() == Some(&b'\n') {
            self.record.clear();
        }
        self.reader.read_until(b'\n', &mut self.record)?;
        Ok((self.record.last() == Some(&b'\n')).then_some(&self.record))
    }

    pub(crate) fn arm(&mut self) -> Result<String> {
        self.seek_to_recent_turn()?;
        let mut turn = None;
        while let Some(record) = self.next_record()? {
            let Some(event) =
                Event::parse(record).filter(|event| event.kind == Some(EventKind::EventMsg))
            else {
                continue;
            };
            let Some(payload) = event.payload else {
                continue;
            };
            if payload.kind == Some(PayloadKind::TaskStarted) {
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

    fn seek_to_recent_turn(&mut self) -> Result<()> {
        let start = self
            .reader
            .get_ref()
            .metadata()?
            .len()
            .saturating_sub(TRANSCRIPT_BUFFER_SIZE as u64);
        if start == 0 {
            return Ok(());
        }

        self.reader.seek(SeekFrom::Start(start))?;
        let tail = self.reader.fill_buf()?;
        let mut records = tail.split_inclusive(|&byte| byte == b'\n');
        let first_len = records.next().map_or(0, <[u8]>::len);
        // A valid start overwrites all earlier turn state. Discard the possibly split first line.
        if records
            .filter(|record| record.ends_with(b"\n"))
            .any(|record| {
                serde_json::from_slice::<Event<'_>>(record).is_ok_and(|event| {
                    event.kind == Some(EventKind::EventMsg)
                        && event
                            .payload
                            .is_some_and(|payload| payload.kind == Some(PayloadKind::TaskStarted))
                })
            })
        {
            self.reader.consume(first_len);
        } else {
            self.reader.seek(SeekFrom::Start(0))?;
        }
        Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    const OLD_START: &[u8] =
        b"{\"type\":\"event_msg\",\"payload\":{\"type\":\"task_started\",\"turn_id\":\"old\"}}\n";
    const NEW_START: &[u8] = b"{\"type\":\"event_msg\",\"payload\":{\"type\":\"\\u0074ask_started\",\"turn_id\":\"new\"}}\n";
    const NEW_END: &[u8] =
        b"{\"type\":\"event_msg\",\"payload\":{\"type\":\"task_complete\",\"turn_id\":\"new\"}}\n";

    #[test]
    fn arms_recent_turn_and_carries_the_partial_record_into_live_following() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("rollout.jsonl");
        let mut data = OLD_START.to_vec();
        data.extend(b"{}\n".repeat(TRANSCRIPT_BUFFER_SIZE));
        data.extend_from_slice(NEW_START);
        data.extend_from_slice(&NEW_END[..NEW_END.len() - 1]);
        fs::write(&path, &data)?;

        let mut probe = Transcript::open(&path)?;
        probe.seek_to_recent_turn()?;
        assert!(probe.reader.stream_position()? > 0);

        let mut transcript = Transcript::open(&path)?;
        assert_eq!(transcript.arm()?, "new");
        assert!(transcript.next_record()?.is_none());
        fs::OpenOptions::new()
            .append(true)
            .open(&path)?
            .write_all(b"\n")?;
        assert_eq!(transcript.next_record()?, Some(NEW_END));
        assert!(Transcript::open(&path)?.arm().is_err());
        Ok(())
    }

    #[test]
    fn falls_back_when_a_start_is_split_or_invalid() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("rollout.jsonl");
        let malformed_start = b"{\"timestamp\":0,\"timestamp\":1,\"type\":\"event_msg\",\"payload\":{\"type\":\"task_started\",\"turn_id\":\"invalid\"}}\n";
        let suffix_len = TRANSCRIPT_BUFFER_SIZE - NEW_START.len() / 2;
        let mut padding = vec![b' '; suffix_len - malformed_start.len()];
        padding.push(b'\n');
        fs::write(&path, [NEW_START, &padding, malformed_start].concat())?;

        let mut probe = Transcript::open(&path)?;
        probe.seek_to_recent_turn()?;
        assert_eq!(probe.reader.stream_position()?, 0);
        assert_eq!(Transcript::open(&path)?.arm()?, "new");
        Ok(())
    }
}
