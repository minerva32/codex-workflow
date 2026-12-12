use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Context, Result};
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
        match read_json(&self.state) {
            Ok(previous) => plan.restore_history(previous, true),
            Err(ReadError::Io(error)) if error.kind() == ErrorKind::NotFound => {}
            Err(ReadError::Json(error)) if error.is_syntax() || error.is_eof() => {}
            Err(error) => return Err(error.into()),
        }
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
        std::mem::swap(plan, &mut revised);
        plan.keep_tracked_state(&mut revised);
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
}
