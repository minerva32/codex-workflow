use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Result, ensure};
use serde::Deserialize;
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::model::Status;
use crate::store::{
    ReadError, lock_file, private_dir, read_json, read_json_if_present, write_json,
};

#[derive(Default, Deserialize)]
pub(crate) struct AgentReport {
    pub(crate) progress: Option<String>,
    pub(crate) result: Option<String>,
    pub(crate) phase: Option<Status>,
    pub(crate) outcome: Option<Status>,
}

pub(crate) fn report_agent(
    directory: &Path,
    child: Uuid,
    update: Map<String, Value>,
) -> Result<()> {
    ensure!(
        !update.is_empty()
            && update
                .keys()
                .all(|key| matches!(key.as_str(), "progress" | "result" | "phase" | "outcome")),
        "Report progress, result, phase, or outcome only."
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
