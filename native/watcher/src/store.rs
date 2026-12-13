use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde::de::DeserializeOwned;
use tempfile::NamedTempFile;

use crate::model::Plan;
use crate::render;

pub(crate) struct Store<'a> {
    pub(crate) directory: &'a Path,
    pub(crate) html: PathBuf,
    state: PathBuf,
    revision: PathBuf,
    authored: SystemTime,
    template: &'a str,
}

impl<'a> Store<'a> {
    pub(crate) fn new(directory: &'a Path, template: &'a str) -> Self {
        Self {
            directory,
            html: directory.join("workflow.html"),
            state: directory.join("workflow-state.json"),
            revision: directory.join("workflow-revision.json"),
            authored: SystemTime::now(),
            template,
        }
    }

    pub(crate) fn restore(&self, plan: &mut Plan) -> Result<()> {
        let continuation = plan.take_continuation_marker()?;
        if let Some(stamp) = continuation {
            self.check_continuation(stamp)?;
        }
        match read_json(&self.state) {
            Ok(mut previous) => {
                if continuation.is_some() {
                    plan.restore_continuation(&mut previous)?;
                }
                plan.restore_history(previous, true);
            }
            Err(ReadError::Io(error))
                if continuation.is_none() && error.kind() == ErrorKind::NotFound => {}
            Err(ReadError::Json(error))
                if continuation.is_none() && (error.is_syntax() || error.is_eof()) => {}
            Err(error) => return Err(error.into()),
        }
        Ok(())
    }

    fn check_continuation(&self, stamp: u128) -> Result<()> {
        let html = fs::read_to_string(&self.html)?;
        ensure!(
            html.split_once("<main>").is_some_and(|(_, tail)| {
                tail.starts_with(&format!("\n  <!-- WorkFlow plan: {stamp} -->"))
            }),
            "The saved WorkFlow plan changed. Read its latest authored stamp before continuing."
        );
        Ok(())
    }

    pub(crate) fn publish(&self, plan: &Plan) -> Result<()> {
        let authored = self
            .authored
            .duration_since(SystemTime::UNIX_EPOCH)?
            .as_nanos();
        let html = render::render(plan, self.template, authored)?;
        write_json(&self.state, plan)?;
        atomic_write(&self.html, html.as_bytes())
    }

    pub(crate) fn revision_lock(&self) -> io::Result<File> {
        let lock = lock_file(&self.directory.join("revision.lock"))?;
        lock.lock()?;
        Ok(lock)
    }

    pub(crate) fn queue_revision(&self, plan: &Plan) -> Result<()> {
        let previous: Plan = read_json(&self.state)?;
        plan.check_live_revision(&previous)?;
        if let Some(stamp) = plan.continuation_marker()? {
            self.check_continuation(stamp)?;
        }
        write_json(&self.revision, plan)
    }

    pub(crate) fn has_revision(&self) -> bool {
        self.revision.is_file()
    }

    pub(crate) fn clear_revision(&self) -> io::Result<()> {
        match fs::remove_file(&self.revision) {
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }

    pub(crate) fn apply_revision(&mut self, plan: &mut Plan) -> Result<()> {
        let Some(mut revised): Option<Plan> = read_json_if_present(&self.revision)? else {
            return Ok(());
        };
        revised.check_live_revision(plan)?;
        let continuation = revised.take_continuation_marker()?;
        if let Some(stamp) = continuation {
            self.check_continuation(stamp)?;
        }
        std::mem::swap(plan, &mut revised);
        plan.keep_tracked_state(&mut revised);
        if continuation.is_some() {
            plan.restore_continuation(&mut revised)?;
        }
        plan.restore_history(revised, false);
        plan.settle_joins();
        self.authored = fs::metadata(&self.revision)?.modified()?;
        self.publish(plan)?;
        self.clear_revision()?;
        Ok(())
    }
}

pub(crate) fn private_dir(path: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(path)
}

pub(crate) fn lock_file(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(path)
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ReadError {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

pub(crate) fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T, ReadError> {
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}

pub(crate) fn read_json_if_present<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    match read_json(path) {
        Ok(value) => Ok(Some(value)),
        Err(ReadError::Io(error)) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("Reading {}", path.display())),
    }
}

pub(crate) fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    atomic_write(path, &serde_json::to_vec(value)?)
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let directory = path.parent().context("Missing output directory")?;
    let mut temporary = NamedTempFile::new_in(directory)?;
    temporary.write_all(bytes)?;
    temporary.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn publish_and_revision_embed_parseable_authored_plan_timestamp() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let template = "<!doctype html><html><body><!-- workflow --></body></html>";
        let mut store = Store::new(dir.path(), template);
        let mut plan: Plan = serde_json::from_value(json!({
            "title": "Store Timestamp Parity",
            "steps": [{"name": "First", "status": "pending", "agent": "alpha"}]
        }))?;
        store.publish(&plan)?;

        let initial_nanos = store
            .authored
            .duration_since(SystemTime::UNIX_EPOCH)?
            .as_nanos();
        let initial_html = fs::read_to_string(&store.html)?;
        let initial_marker = format!("<main>\n  <!-- WorkFlow plan: {initial_nanos} -->");
        assert_eq!(initial_html.matches(&initial_marker).count(), 1);

        let revised: Plan = serde_json::from_value(json!({
            "title": "Store Timestamp Parity",
            "steps": [
                {"name": "First", "status": "pending", "agent": "alpha"},
                {"name": "Second", "status": "pending", "after": [1]}
            ]
        }))?;
        store.queue_revision(&revised)?;
        let expected_revision_nanos = fs::metadata(&store.revision)?
            .modified()?
            .duration_since(SystemTime::UNIX_EPOCH)?
            .as_nanos();
        store.apply_revision(&mut plan)?;

        let updated_html = fs::read_to_string(&store.html)?;
        let updated_marker = format!("<main>\n  <!-- WorkFlow plan: {expected_revision_nanos} -->");
        assert_eq!(updated_html.matches(&updated_marker).count(), 1);
        assert!(updated_html.contains("Second"));
        Ok(())
    }

    #[test]
    fn resumes_only_the_saved_revision_and_carries_stable_results_and_attempts() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::new(dir.path(), "<body><!-- workflow --></body>");
        let previous: Plan = serde_json::from_value(json!({
            "title": "Resume confirmed",
            "steps": [
                {"name":"Evidence","status":"completed","result":"verified report"},
                {"name":"Working","status":"in_progress","progress":"last milestone"},
                {"name":"Retry","status":"cancelled","attempt":2,"result":"stop evidence"},
                {"name":"Fresh","status":"completed","result":"unrelated old result"}
            ]
        }))?;
        store.publish(&previous)?;
        let marker = store
            .authored
            .duration_since(SystemTime::UNIX_EPOCH)?
            .as_nanos();
        let next = |marker: Option<String>| {
            let mut plan = json!({
                "title": "Resume confirmed", "steps": [
                    {"name":"Evidence","status":"pending"},
                    {"name":"Working","status":"in_progress"},
                    {"name":"Retry","status":"pending","attempt":3,"agent":"new_attempt"},
                    {"name":"Replacement","status":"pending"}
                ]
            });
            if let Some(marker) = marker {
                plan["continues_from"] = json!(marker);
            }
            serde_json::from_value::<Plan>(plan)
        };
        let mut ordinary = next(None)?;
        store.restore(&mut ordinary)?;
        assert_eq!(ordinary.steps[0].status, crate::model::Status::Pending);
        assert!(ordinary.steps[0].result.is_none());
        let mut stale = next(Some((marker - 1).to_string()))?;
        assert!(store.restore(&mut stale).is_err());

        let mut resumed = next(Some(marker.to_string()))?;
        store.restore(&mut resumed)?;
        assert_eq!(resumed.steps[0].status, crate::model::Status::Completed);
        assert_eq!(resumed.steps[0].result.as_deref(), Some("verified report"));
        assert_eq!(resumed.steps[1].progress.as_deref(), Some("last milestone"));
        assert_eq!(resumed.steps[2].attempt().get(), 3);
        let state = serde_json::to_value(&resumed)?;
        assert_eq!(state["steps"][2]["history"][0]["summary"], "stop evidence");
        assert!(resumed.steps[3].result.is_none());
        assert!(state.get("continues_from").is_none());
        Ok(())
    }

    #[test]
    fn preserves_continuity_on_same_attempt_and_resets_on_retry() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut store = Store::new(dir.path(), "<body><!-- workflow --></body>");
        let initial: Plan = serde_json::from_value(json!({
            "title": "Continuity Lifecycle",
            "steps": [
                {"name": "Tracked", "status": "in_progress", "agent": "alpha", "continuity": "reused"},
                {"name": "Manual", "status": "failed", "continuity": "reused", "result": "failed pass"}
            ]
        }))?;
        store.publish(&initial)?;

        let mut same_attempt: Plan = serde_json::from_value(json!({
            "title": "Continuity Lifecycle",
            "steps": [
                {"name": "Tracked", "status": "verifying", "agent": "alpha"},
                {"name": "Manual", "status": "failed"}
            ]
        }))?;
        store.restore(&mut same_attempt)?;
        assert_eq!(
            same_attempt.steps[0].continuity,
            Some(crate::model::Continuity::Reused)
        );
        assert_eq!(
            same_attempt.steps[1].continuity,
            Some(crate::model::Continuity::Reused)
        );

        let mut live = same_attempt;
        let revised: Plan = serde_json::from_value(json!({
            "title": "Continuity Lifecycle",
            "steps": [
                {"name": "Tracked", "status": "pending", "agent": "alpha"},
                {"name": "Manual", "status": "in_progress", "attempt": 2}
            ]
        }))?;
        store.queue_revision(&revised)?;
        store.apply_revision(&mut live)?;
        assert_eq!(
            live.steps[0].continuity,
            Some(crate::model::Continuity::Reused)
        );
        assert_eq!(live.steps[1].continuity, None);
        let serialized = serde_json::to_value(&live)?;
        assert_eq!(serialized["steps"][1]["history"][0]["continuity"], "reused");
        assert!(serialized["steps"][1].get("continuity").is_none());
        Ok(())
    }
}
