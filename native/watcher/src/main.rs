mod agents;
mod model;
#[path = "../../panel_open.rs"]
mod panel_open;
mod render;
mod reports;
mod store;
mod transcript;
mod viewer;
mod watch;

use std::env;
use std::fs::TryLockError;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::Parser;
use serde::Serialize;
use uuid::Uuid;

use crate::model::Plan;
use crate::store::{Store, lock_file, private_dir};
use crate::transcript::Sessions;
use crate::watch::Watch;

#[derive(Parser)]
#[command(version, about = "Persist and serve a local WorkFlow snapshot.")]
struct Args {
    #[arg(long, hide = true)]
    serve: Option<PathBuf>,
    #[arg(long, hide = true, requires = "serve")]
    detach: bool,
    #[arg(long, help = "Follow Codex subagent lifecycle events for this chat.")]
    watch_agents: bool,
    #[arg(
        long,
        value_name = "PARENT_THREAD_ID",
        help = "Save a progress or result update for the parent WorkFlow watcher."
    )]
    report_agent: Option<Uuid>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Prepared<'a> {
    url: &'a str,
    mobile_url: String,
    path: &'a Path,
    open_panel: bool,
    publication: Publication,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Publication {
    Applied,
    Queued,
}

fn write_stdout(value: &impl Serialize) -> Result<()> {
    let mut stdout = io::stdout().lock();
    serde_json::to_writer(&mut stdout, value)?;
    stdout.write_all(b"\n")?;
    stdout.flush()?;
    Ok(())
}

fn main() -> Result<()> {
    let args = Args::parse();
    if let Some(path) = args.serve {
        if args.detach {
            rustix::process::setsid().context("Detaching the loopback viewer")?;
        }
        return viewer::serve(&path);
    }
    let thread = env::var("CODEX_THREAD_ID")
        .context("Missing CODEX_THREAD_ID")?
        .parse::<Uuid>()
        .context("Invalid CODEX_THREAD_ID")?;
    let home = env::home_dir()
        .context("Could not locate the home directory")?
        .join(".codex");
    let root = home.join("workflow-panels");
    let input = io::stdin().lock();
    if let Some(parent) = args.report_agent {
        return reports::report_agent(
            &root.join(parent.to_string()),
            thread,
            serde_json::from_reader(input)?,
        );
    }

    let mut plan: Plan = serde_json::from_reader(input)?;
    plan.validate()?;
    let directory = root.join(thread.to_string());
    let template = render::template()?;
    let mut store = Store::new(&directory, &template);
    let watch = if args.watch_agents {
        let workers = plan.worker_paths()?;
        let codex_home = env::var_os("CODEX_HOME")
            .filter(|path| !path.is_empty())
            .map_or(home, PathBuf::from);
        let sessions = Sessions::locate(codex_home.join("sessions"), thread)?;
        Some((workers, sessions))
    } else {
        None
    };

    private_dir(&directory)?;
    let revision_lock = store.revision_lock()?;
    let lock = lock_file(&directory.join("viewer.lock"))?;
    if let Err(error) = lock.try_lock() {
        if matches!(error, TryLockError::WouldBlock) && watch.is_none() {
            store.queue_revision(&plan)?;
            return prepared(&directory, &store.html, Publication::Queued);
        }
        return Err(error).context("This chat already has an active WorkFlow watcher");
    }
    let watch = watch
        .map(|(workers, sessions)| {
            Watch::start(workers, sessions, store.directory.join("agent-reports"))
        })
        .transpose()?;
    store.restore(&mut plan)?;
    store.publish(&plan)?;
    store.clear_revision()?;
    prepared(&directory, &store.html, Publication::Applied)?;

    if let Some(watch) = watch {
        drop(revision_lock);
        let outcome = watch.run(&mut plan, &mut store);
        let revision_lock = store.revision_lock()?;
        store.apply_revision(&mut plan)?;
        drop(lock);
        drop(revision_lock);
        return outcome;
    }
    drop(lock);
    Ok(())
}

fn prepared(directory: &Path, html: &Path, publication: Publication) -> Result<()> {
    let url = viewer::open(directory, html)?;
    write_stdout(&Prepared {
        url: &url,
        mobile_url: viewer::mobile_url(&url),
        path: html,
        open_panel: !panel_open::opened(directory)?,
        publication,
    })
}
