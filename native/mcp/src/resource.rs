use std::{fs, io, path::PathBuf};

use serde_json::value::{RawValue, to_raw_value};
use serde_json::{Value, json};

pub(crate) const URI: &str = "ui://workflow-dag/panel.html";
const MIME_TYPE: &str = "text/html;profile=mcp-app";

pub(crate) fn list() -> Value {
    json!({"resources": [{"uri": URI, "name": "WorkFlow", "mimeType": MIME_TYPE}]})
}

pub(crate) struct Cache {
    template: PathBuf,
    bridge: PathBuf,
    cached: Option<Cached>,
}

struct Cached {
    template: Vec<u8>,
    bridge: Vec<u8>,
    result: Box<RawValue>,
}

impl Cache {
    pub(crate) fn new(home: &std::path::Path, bridge: PathBuf) -> Self {
        Self {
            template: home.join("skills/workflow-panel/scripts/workflow.html"),
            bridge,
            cached: None,
        }
    }

    pub(crate) fn read(&mut self) -> io::Result<&RawValue> {
        let previous = self.cached.take();
        // Read both files on every request to preserve access checks and see same-size edits.
        let template = fs::read(&self.template)?;
        let bridge = fs::read(&self.bridge)?;
        let cached =
            match previous.filter(|entry| entry.template == template && entry.bridge == bridge) {
                Some(entry) => entry,
                None => Cached {
                    result: to_raw_value(&build_result(&template, &bridge))?,
                    template,
                    bridge,
                },
            };
        Ok(&self.cached.insert(cached).result)
    }
}

fn build_result(template: &[u8], bridge: &[u8]) -> Value {
    let text = assemble(template, bridge);
    let mut result = json!({"contents": [{
        "uri": URI, "mimeType": MIME_TYPE, "text": null,
        "_meta": {
            "ui": {"prefersBorder": false},
            "openai/ui": {"availableDisplayModes": ["fullscreen"], "preferredDisplayMode": "fullscreen"},
        },
    }]});
    result["contents"][0]["text"] = Value::String(text);
    result
}

fn assemble(template: &[u8], bridge: &[u8]) -> String {
    let template = String::from_utf8_lossy(template).replacen(
        "<!-- workflow -->",
        "<main id=\"workflow-loading\" role=\"status\">WorkFlow 연결 중…</main>",
        1,
    );
    let Some((before, after)) = template.split_once("</body>") else {
        return template;
    };
    let bridge = String::from_utf8_lossy(bridge);
    let mut text = String::with_capacity(template.len() + bridge.len() + "<script></script>".len());
    text.push_str(before);
    text.push_str("<script>");
    let mut chunks = bridge.split("</script");
    text.push_str(chunks.next().unwrap_or_default());
    for chunk in chunks {
        text.push_str(r"<\/script");
        text.push_str(chunk);
    }
    text.push_str("</script></body>");
    text.push_str(after);
    text
}
