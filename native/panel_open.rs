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
    let mut events = BufReader::new(events);
    let mut line = Vec::new();
    while events.read_until(b'\n', &mut line)? != 0 {
        if was_fullscreen(&line) {
            remember(directory)?;
            return Ok(true);
        }
        line.clear();
    }
    Ok(false)
}

fn was_fullscreen(line: &[u8]) -> bool {
    // An event can match only if the mode is literal or the line uses escapes.
    (line.contains(&b'\\')
        || str::from_utf8(line).is_ok_and(|line| line.contains("\"fullscreen\"")))
        && serde_json::from_slice::<Value>(line)
            .is_ok_and(|event| event["mode"].as_str() == Some("fullscreen"))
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

#[cfg(test)]
mod tests {
    use super::was_fullscreen;

    #[test]
    fn detects_only_valid_fullscreen_observations() {
        for line in [
            &br#"{"mode":"fullscreen"}"#[..],
            br#"{"m\u006fde":"fullscre\u0065n"}"#,
            br#"{"mode":null,"mode":"fullscreen"}"#,
            br#"{"$serde_json::private::RawValue":"{\"mode\":\"fullscreen\"}"}"#,
        ] {
            assert!(was_fullscreen(line));
        }

        for line in [
            &br#"{"mode":"inline"}"#[..],
            br#"{"mode":"fullscreen","mode":null}"#,
            br#"[{"mode":"fullscreen"}]"#,
            br#"{"mode":"fullscreen","count":1e999}"#,
            br#"{"mode":"fullscreen"} trailing"#,
            b"{\"mode\":\"fullscreen\",\"inspector\":\"\xff\"}",
        ] {
            assert!(!was_fullscreen(line));
        }
    }
}
