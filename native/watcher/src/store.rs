use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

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
    template: &'a str,
}

impl<'a> Store<'a> {
    pub(crate) fn new(directory: &'a Path, template: &'a str) -> Self {
        Self {
            directory,
            html: directory.join("workflow.html"),
            state: directory.join("workflow-state.json"),
            template,
        }
    }

    pub(crate) fn restore(&self, plan: &mut Plan) -> Result<()> {
        match read_json(&self.state) {
            Ok(previous) => plan.restore_history(previous),
            Err(ReadError::Io(error)) if error.kind() == ErrorKind::NotFound => {}
            Err(ReadError::Json(error)) if error.is_syntax() || error.is_eof() => {}
            Err(error) => return Err(error.into()),
        }
        Ok(())
    }

    pub(crate) fn publish(&self, plan: &Plan) -> Result<()> {
        let html = render::render(plan, self.template)?;
        write_json(&self.state, plan)?;
        atomic_write(&self.html, html.as_bytes())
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
