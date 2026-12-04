use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use serde_json::Value;

const MARKER: &str = "desktop-opened";

pub(crate) fn opened(directory: &Path) -> io::Result<bool> {
    if directory.join(MARKER).try_exists()? {
        return Ok(true);
    }

    // Migrate desktop observations from installs that tracked only the active tab.
    let had_presence = match fs::read_dir(directory.join("panel-presence")) {
        Ok(mut entries) => entries.next().transpose()?.is_some(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(error),
    };
    if had_presence {
        remember(directory)?;
        return Ok(true);
    }
    let events = match File::open(directory.join("app-events.jsonl")) {
        Ok(events) => events,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    for line in BufReader::new(events).split(b'\n') {
        let line = line?;
        if let Ok(event) = serde_json::from_slice::<Value>(&line)
            && event["mode"].as_str() == Some("fullscreen")
        {
            remember(directory)?;
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn remember(directory: &Path) -> io::Result<bool> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    match options.open(directory.join(MARKER)) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(error),
    }
}
