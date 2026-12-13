use std::borrow::Cow;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Result, ensure};
use serde::Deserialize;
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::model::{Continuity, Status, Step};
use crate::store::{
    ReadError, lock_file, private_dir, read_json, read_json_if_present, write_json,
};

#[derive(Default, Deserialize)]
pub(crate) struct AgentReport {
    pub(crate) progress: Option<String>,
    pub(crate) result: Option<String>,
    pub(crate) phase: Option<Status>,
    pub(crate) outcome: Option<Status>,
    pub(crate) continuity: Option<Continuity>,
}

pub(crate) struct TerminalEvent {
    status: Status,
    initial_result: Option<String>,
    initial_continuity: Option<Continuity>,
}

impl TerminalEvent {
    pub(crate) fn new(status: Status, step: &Step) -> Self {
        Self {
            status,
            initial_result: step.result.clone(),
            initial_continuity: step.continuity,
        }
    }

    pub(crate) fn apply(&self, step: &mut Step, report: &AgentReport) -> bool {
        let status = if self.status == Status::Completed {
            report
                .outcome
                .filter(|outcome| outcome.terminal())
                .unwrap_or(self.status)
        } else {
            self.status
        };
        let result = terminal_result(step, status, report)
            .or_else(|| self.initial_result.as_deref().map(Cow::Borrowed));
        let continuity = report.continuity.or(self.initial_continuity);
        let result_changed = result.as_deref() != step.result.as_deref();
        let continuity_changed = continuity != step.continuity;
        let changed = step.status != status || result_changed || continuity_changed;
        step.status = status;
        if result_changed {
            step.result = result.map(Cow::into_owned);
        }
        if continuity_changed {
            step.continuity = continuity;
        }
        changed
    }
}

fn terminal_result<'a>(
    step: &Step,
    status: Status,
    report: &'a AgentReport,
) -> Option<Cow<'a, str>> {
    if let Some(result) = report.result.as_deref().filter(|text| !text.is_empty()) {
        return Some(Cow::Borrowed(result));
    }
    if status != Status::Cancelled {
        return None;
    }
    let progress = report
        .progress
        .as_deref()
        .filter(|text| !text.is_empty())
        .or(step.progress.as_deref().filter(|text| !text.is_empty()));
    Some(progress.map_or(
        Cow::Borrowed("작업 실행이 중단됐습니다."),
        |progress| {
            Cow::Owned(format!(
                "작업 실행이 중단됐습니다.\n마지막 진행 보고\n{progress}"
            ))
        },
    ))
}

pub(crate) fn report_agent(
    directory: &Path,
    child: Uuid,
    update: Map<String, Value>,
) -> Result<()> {
    ensure!(
        !update.is_empty()
            && update.keys().all(|key| matches!(
                key.as_str(),
                "progress" | "result" | "phase" | "outcome" | "continuity"
            )),
        "Report progress, result, phase, outcome, or continuity only."
    );
    for (field, limit) in [("progress", 240), ("result", 700)] {
        if let Some(value) = update.get(field) {
            ensure!(
                value
                    .as_str()
                    .is_some_and(|text| text.chars().count() <= limit),
                "{field} must be text of at most {limit} characters."
            );
        }
    }
    let status = |field: &str| {
        update
            .get(field)
            .and_then(|value| Status::deserialize(value).ok())
    };
    ensure!(
        !update.contains_key("phase") || status("phase").is_some_and(Status::active),
        "Invalid active phase."
    );
    ensure!(
        !update.contains_key("outcome") || status("outcome").is_some_and(Status::terminal),
        "Invalid terminal outcome."
    );
    ensure!(
        !update.contains_key("continuity")
            || update
                .get("continuity")
                .and_then(|value| Continuity::deserialize(value).ok())
                .is_some(),
        "Invalid continuity."
    );
    ensure!(
        directory.join("viewer.json").is_file(),
        "No prepared workflow for the parent chat."
    );
    let reports = directory.join("agent-reports");
    private_dir(&reports)?;
    let path = reports.join(format!("{child}.json"));
    let lock = lock_file(&path.with_extension("lock"))?;
    lock.lock()?;
    let mut current = read_json_if_present::<Map<String, Value>>(&path)?.unwrap_or_default();
    current.extend(update);
    write_json(&path, &current)
}

pub(crate) struct ReportCache {
    path: Option<PathBuf>,
    stamp: Option<SystemTime>,
    report: AgentReport,
}

impl ReportCache {
    pub(crate) fn new(reports: &Path, child: &str) -> Self {
        Self {
            path: Uuid::parse_str(child)
                .ok()
                .map(|uuid| reports.join(format!("{uuid}.json"))),
            stamp: None,
            report: AgentReport::default(),
        }
    }

    pub(crate) fn get(&mut self) -> Result<&AgentReport> {
        let Some(path) = &self.path else {
            return Ok(&self.report);
        };
        let read = || -> Result<_, ReadError> {
            let stamp = fs::metadata(path)?.modified()?;
            if self.stamp == Some(stamp) {
                return Ok(None);
            }
            let report = read_json(path)?;
            Ok(Some((stamp, report)))
        };
        match read() {
            Ok(Some((stamp, report))) => {
                self.stamp = Some(stamp);
                self.report = report;
            }
            Ok(None) => {}
            Err(ReadError::Io(error)) if error.kind() == ErrorKind::NotFound => {
                self.stamp = None;
                self.report = AgentReport::default();
            }
            Err(ReadError::Json(_)) => {
                self.stamp = None;
                self.report = AgentReport::default();
            }
            Err(error) => return Err(error.into()),
        }
        Ok(&self.report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn validates_continuity_in_agent_reports_and_applies_on_terminal() -> Result<()> {
        let dir = tempfile::tempdir()?;
        fs::write(dir.path().join("viewer.json"), "{}")?;
        let child = Uuid::from_u128(7);

        for bad in [
            json!({"continuity": "fresh"}),
            json!({"continuity": ""}),
            json!({"continuity": null}),
            json!({"continuity": 1}),
            json!({"continuity": true}),
            json!({"continuity": ["reused"]}),
        ] {
            let map = bad
                .as_object()
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("expected object"))?;
            assert!(report_agent(dir.path(), child, map).is_err());
        }

        let valid = json!({"continuity": "reused", "phase": "verifying"})
            .as_object()
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("expected object"))?;
        report_agent(dir.path(), child, valid)?;

        let mut step: Step = serde_json::from_value(json!({
            "name": "Worker",
            "status": "verifying"
        }))?;
        let event = TerminalEvent::new(Status::Completed, &step);
        let mut cache = ReportCache::new(&dir.path().join("agent-reports"), &child.to_string());
        assert!(event.apply(&mut step, cache.get()?));
        assert_eq!(step.continuity, Some(Continuity::Reused));

        let late = json!({"continuity": "replaced", "result": "done"})
            .as_object()
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("expected object"))?;
        report_agent(dir.path(), child, late)?;
        // Force a fresh cache read regardless of filesystem timestamp granularity.
        let mut fresh_cache =
            ReportCache::new(&dir.path().join("agent-reports"), &child.to_string());
        assert!(event.apply(&mut step, fresh_cache.get()?));
        assert_eq!(step.continuity, Some(Continuity::Replaced));
        assert_eq!(step.result.as_deref(), Some("done"));
        Ok(())
    }
}
