use std::{fs, io, path::Path};

use serde_json::{Value, json};

pub(crate) const URI: &str = "ui://workflow-dag/panel.html";
const MIME_TYPE: &str = "text/html;profile=mcp-app";

pub(crate) fn list() -> Value {
    json!({"resources": [{"uri": URI, "name": "WorkFlow", "mimeType": MIME_TYPE}]})
}

pub(crate) fn read(home: &Path, bridge: &Path) -> io::Result<Value> {
    let template = fs::read(home.join("skills/workflow-panel/scripts/workflow.html"))?;
    let bridge = fs::read(bridge)?;
    let text = String::from_utf8_lossy(&template)
        .replacen(
            "<!-- workflow -->",
            "<main id=\"workflow-loading\" role=\"status\">WorkFlow 연결 중…</main>",
            1,
        )
        .replacen(
            "</body>",
            &format!(
                "<script>{}</script></body>",
                String::from_utf8_lossy(&bridge).replace("</script", "<\\/script")
            ),
            1,
        );
    Ok(json!({"contents": [{
        "uri": URI, "mimeType": MIME_TYPE, "text": text,
        "_meta": {
            "ui": {"prefersBorder": false},
            "openai/ui": {"availableDisplayModes": ["fullscreen"], "preferredDisplayMode": "fullscreen"},
        },
    }]}))
}
