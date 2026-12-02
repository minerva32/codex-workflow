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
        let html = render::render(plan, self.template)?.replacen(
            "<main>",
            &format!("<main>\n  <!-- WorkFlow plan: {authored} -->"),
            1,
        );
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
        plan.keep_tracked_state(&revised);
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
