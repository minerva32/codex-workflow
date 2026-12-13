#[path = "turn_lineage.rs"]
mod turn_lineage;

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Seek};
#[cfg(unix)]
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::SystemTime;

use self::turn_lineage::{Attribution, Lineage};
use crate::panels::fingerprint;
use chrono::DateTime;
use regex::Regex;
use serde::Deserialize;

#[cfg(unix)]
type FileIdentity = (u64, u64);
#[cfg(not(unix))]
type FileIdentity = SystemTime;

pub(crate) struct Turns {
    sessions: PathBuf,
    cursors: RefCell<HashMap<String, Cursor>>,
}

impl Turns {
    pub(crate) fn new(sessions: PathBuf) -> Self {
        Self {
            sessions,
            cursors: RefCell::default(),
        }
    }

    pub(crate) fn render(
        &self,
        thread: &str,
        snapshot_time: SystemTime,
        main: &str,
    ) -> Option<String> {
        self.transcript_path(thread)?;
        let mut cursors = self.cursors.borrow_mut();
        let cursor = cursors.get_mut(thread)?;
        if let Err(error) = cursor.refresh() {
            if error.kind() == io::ErrorKind::NotFound {
                cursors.remove(thread);
            }
            return None;
        }
        let turn = cursor.turn.as_ref()?;
        let authored = main
            .strip_prefix("<main>\n  <!-- WorkFlow plan: ")
            .and_then(|tail| tail.split_once(" -->"))
            .and_then(|(stamp, _)| stamp.parse::<u64>().ok())
            .and_then(|nanos| {
                SystemTime::UNIX_EPOCH.checked_add(std::time::Duration::from_nanos(nanos))
            });
        if !turn.lineage.owns_plan(authored, snapshot_time) {
            return Some(turn.markup());
        }
        if turn.state != State::Running {
            return settle_authored(main, turn.state);
        }
        turn.steering.as_ref().map(|steer| {
            let applied = authored.is_some_and(|at| at > steer.at)
                && applied_request(main) == Some(steer.id.as_str());
            let label = if applied {
                " · 추가 요청 반영 완료</span></header>"
            } else {
                " · 추가 요청 검토 중</span></header>"
            };
            main.replacen("</span></header>", label, 1)
        })
    }

    pub(crate) fn transcript_path(&self, thread: &str) -> Option<PathBuf> {
        let mut cursors = self.cursors.borrow_mut();
        if let Some(cursor) = cursors.get(thread) {
            return Some(cursor.path.clone());
        }
        let path = locate(&self.sessions, &format!("-{thread}.jsonl"), 3)?;
        cursors.insert(
            thread.to_owned(),
            Cursor {
                path: path.clone(),
                offset: 0,
                identity: None,
                turn: None,
            },
        );
        Some(path)
    }
}

fn locate(directory: &Path, suffix: &str, depth: u8) -> Option<PathBuf> {
    for entry in fs::read_dir(directory).ok()?.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_file()
            && entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.ends_with(suffix))
        {
            return Some(entry.path());
        }
        if kind.is_dir()
            && depth > 0
            && let Some(path) = locate(&entry.path(), suffix, depth - 1)
        {
            return Some(path);
        }
    }
    None
}

struct Cursor {
    path: PathBuf,
    offset: u64,
    identity: Option<FileIdentity>,
    turn: Option<Turn>,
}

impl Cursor {
    fn refresh(&mut self) -> io::Result<()> {
        let mut file = File::open(&self.path)?;
        let metadata = file.metadata()?;
        #[cfg(unix)]
        let identity = Some((metadata.dev(), metadata.ino()));
        #[cfg(not(unix))]
        let identity = metadata.created().ok();
        let length = metadata.len();
        if identity != self.identity || length < self.offset {
            self.identity = identity;
            self.offset = 0;
            self.turn = None;
        }
        if length == self.offset {
            return Ok(());
        }
        file.seek(io::SeekFrom::Start(self.offset))?;
        let mut reader = BufReader::new(file);
        let mut line = Vec::new();
        loop {
            line.clear();
            let bytes = reader.read_until(b'\n', &mut line)?;
            if line.last() != Some(&b'\n') {
                break;
            }
            self.offset += bytes as u64;
            if let Ok(record) = serde_json::from_slice::<Record<'_>>(&line)
                && record.kind == "event_msg"
                && let Some(event) = record.payload
            {
                self.apply(record.timestamp, event);
            }
        }
        Ok(())
    }

    fn apply(&mut self, timestamp: Option<&str>, event: TurnEvent<'_>) {
        let Some(id) = event.turn_id.filter(|id| !id.is_empty()) else {
            return;
        };
        match event.kind {
            "task_started" => {
                let Some(started) =
                    timestamp.and_then(|value| DateTime::parse_from_rfc3339(value).ok())
                else {
                    return;
                };
                let previous = self.turn.as_ref().map(|turn| {
                    (
                        turn.id.as_str(),
                        &turn.lineage,
                        turn.state == State::Cancelled,
                    )
                });
                let lineage = Lineage::start(
                    id,
                    started.into(),
                    event.turn_attribution.as_ref(),
                    previous,
                );
                self.turn = Some(Turn {
                    id: id.to_owned(),
                    lineage,
                    state: State::Running,
                    requests: Vec::new(),
                    steering: None,
                    work_label: None,
                });
            }
            "task_complete" | "turn_aborted" => {
                if let Some(turn) = self.turn.as_mut().filter(|turn| turn.id == id) {
                    turn.state = if event.kind == "task_complete" {
                        State::Completed
                    } else {
                        State::Cancelled
                    };
                }
            }
            "item_completed" => {
                if let Some(turn) = self
                    .turn
                    .as_mut()
                    .filter(|turn| turn.id == id && turn.state == State::Running)
                    && let Some(item) = event.item
                {
                    turn.observe(item, timestamp);
                }
            }
            _ => {}
        }
    }
}

#[derive(Deserialize)]
struct Record<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    timestamp: Option<&'a str>,
    #[serde(borrow)]
    payload: Option<TurnEvent<'a>>,
}

#[derive(Deserialize)]
struct TurnEvent<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    turn_id: Option<&'a str>,
    #[serde(borrow)]
    turn_attribution: Option<Attribution<'a>>,
    #[serde(borrow)]
    item: Option<Item<'a>>,
}

#[derive(Deserialize)]
struct Item<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    tool: Option<&'a str>,
    server: Option<&'a str>,
    status: Option<&'a str>,
    client_id: Option<&'a str>,
    id: Option<&'a str>,
    arguments: Option<serde_json::Value>,
}

struct Turn {
    id: String,
    lineage: Lineage,
    state: State,
    requests: Vec<String>,
    steering: Option<Steering>,
    work_label: Option<String>,
}

struct Steering {
    at: SystemTime,
    id: String,
}

fn applied_request(main: &str) -> Option<&str> {
    main.strip_prefix("<main>\n  <!-- WorkFlow plan: ")?
        .split_once(" -->")?
        .1
        .strip_prefix("\n  <!-- WorkFlow request: ")?
        .split_once(" -->")
        .map(|(id, _)| id)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Running,
    Completed,
    Cancelled,
}

impl Turn {
    fn observe(&mut self, item: Item<'_>, timestamp: Option<&str>) {
        match item.kind {
            "UserMessage" if item.client_id.is_some() => {
                let Some(id) = item.id else {
                    return;
                };
                if self.requests.iter().any(|seen| seen == id) {
                    return;
                }
                if (!self.requests.is_empty() || self.lineage.is_goal)
                    && let Some(at) =
                        timestamp.and_then(|stamp| DateTime::parse_from_rfc3339(stamp).ok())
                {
                    self.steering = Some(Steering {
                        at: at.into(),
                        id: id.to_owned(),
                    });
                }
                self.requests.push(id.to_owned());
            }
            "McpToolCall"
                if item.server == Some("codex_app")
                    && item.tool == Some("update_running_summary")
                    && item.status == Some("completed") =>
            {
                if let Some(label) = item
                    .arguments
                    .as_ref()
                    .and_then(|args| args["labels"].as_array())
                    .and_then(|labels| labels.first())
                    .and_then(serde_json::Value::as_str)
                {
                    let label = label.split_whitespace().collect::<Vec<_>>().join(" ");
                    if !label.is_empty() {
                        self.work_label = Some(label.chars().take(80).collect());
                    }
                }
            }
            "CommandExecution" | "McpToolCall" | "FileChange" | "SubAgentActivity" => {
                self.work_label
                    .get_or_insert_with(|| "작업 진행".to_owned());
            }
            _ => {}
        }
    }

    fn markup(&self) -> String {
        let mut phases = vec!["요청 검토"];
        if let Some(label) = &self.work_label {
            phases.push(label);
        }
        phases.push("응답 전달");
        let complete = phases.len();
        let active = usize::from(self.work_label.is_some());
        let completed = if self.state == State::Completed {
            complete
        } else {
            active
        };
        let mut progress = format!("{completed} / {complete} 완료");
        if self.state == State::Running {
            progress = format!("1개 실행 중 · {progress}");
            if self.steering.is_some() {
                progress.push_str(" · 추가 요청 검토 중");
            }
        }
        let mut rows = String::new();
        for (wave, name) in phases.into_iter().enumerate() {
            let number = wave + 1;
            let (status, state, progress_text, result_text) =
                match (wave, self.state == State::Completed) {
                    (_, true) if number == complete => {
                        ("completed", "완료", "", "채팅 응답이 완료됐습니다.")
                    }
                    (_, true) => ("completed", "완료", "", ""),
                    (index, false) if index < active => ("completed", "완료", "", ""),
                    (index, false) if index > active => ("pending", "대기", "", ""),
                    _ if self.state == State::Cancelled => {
                        ("cancelled", "중단", "", "채팅 실행이 중단됐습니다.")
                    }
                    _ if self.steering.is_some() => (
                        "in_progress",
                        "진행 중",
                        "추가 요청을 확인하고 있습니다.",
                        "",
                    ),
                    _ if active == 0 => (
                        "in_progress",
                        "진행 중",
                        "현재 요청을 확인하고 있습니다.",
                        "",
                    ),
                    _ => (
                        "in_progress",
                        "진행 중",
                        "현재 요청의 작업을 진행하고 있습니다.",
                        "",
                    ),
                };
            let after = if wave == 0 {
                String::new()
            } else {
                wave.to_string()
            };
            let name = escape(name);
            let node = format!(
                include_str!("../../watcher/src/markup/node.html"),
                status = status,
                number = number,
                wave = wave,
                after = after,
                name = name,
                state = state,
                progress_text = progress_text,
                result_text = result_text,
                attempt = 1,
                detail = "",
                history = "[]",
                continuity = "",
                described_by = "",
                assignee_label = "",
                assignee_task = "",
                relation = "",
            );
            rows.push_str(&format!("<section class=\"lane\" aria-labelledby=\"wave-{number}\"><h2 id=\"wave-{number}\">Wave {number}</h2><ul>{node}</ul></section>"));
        }
        let main = format!(
            include_str!("../../watcher/src/markup/main.html"),
            title = "현재 요청",
            step_count = complete,
            lane_count = complete,
            completed = completed,
            progress = progress,
            handoffs = "",
            rows = rows,
        );
        let run = fingerprint(self.id.as_bytes());
        main.replacen(
            r#"<header class="top">"#,
            &format!(r#"<header class="top" data-workflow-turn="{run}">"#),
            1,
        )
    }
}

#[expect(
    clippy::expect_used,
    reason = "these patterns match the crate-owned workflow template"
)]
fn settle_authored(main: &str, state: State) -> Option<String> {
    const NODE: &str = r#"<button class="node "#;
    const HEADER: &str = r#"<header class="top"><p>WorkFlow</p><span>"#;
    static ACTIVE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(
            r#"(?s){NODE}(?:in_progress|verifying)"[^>]*>.*?</button>"#
        ))
        .expect("valid node markup pattern")
    });
    static LABEL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"<span class="state">[^<]*</span>"#).expect("valid stage label pattern")
    });
    static RESULT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"data-result="[^"]*""#).expect("valid result attribute pattern")
    });
    static COUNT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(r#"{HEADER}[0-9]+개 실행 중 · "#))
            .expect("valid header summary pattern")
    });
    let (status, label, result, header) = match state {
        State::Cancelled => ("cancelled", "중단", "채팅 실행이 중단됐습니다.", "중단 · "),
        State::Completed => (
            "blocked",
            "확인 필요",
            "채팅 응답은 끝났지만 이 단계의 종료는 확인되지 않았습니다.",
            "확인 필요 · ",
        ),
        State::Running => return None,
    };
    let mut active = ACTIVE.find_iter(main);
    let first = active.next()?;
    let label = format!(r#"<span class="state">{label}</span>"#);
    let result = format!(r#"data-result="{result}""#);
    let mut markup = String::with_capacity(main.len());
    let mut end = 0;
    for node in std::iter::once(first).chain(active) {
        let status_start = node.start() + NODE.len();
        let status_end = status_start + main[status_start..node.end()].find('"')?;
        let button_start = markup.len() + (node.start() - end);
        markup.push_str(&main[end..status_start]);
        markup.push_str(status);
        markup.push_str(&main[status_end..node.end()]);
        if let Some(old) = LABEL.find(&markup[button_start..]) {
            markup.replace_range(button_start + old.start()..button_start + old.end(), &label);
        }
        if let Some(old) = RESULT.find(&markup[button_start..]) {
            markup.replace_range(
                button_start + old.start()..button_start + old.end(),
                &result,
            );
        }
        end = node.end();
    }
    markup.push_str(&main[end..]);
    if let Some(count) = COUNT.find(&markup) {
        markup.replace_range(count.start() + HEADER.len()..count.end(), header);
    }
    Some(markup)
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
