#![expect(
    clippy::unwrap_used,
    reason = "fixture setup and transport failures should fail the test"
)]

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};
use uuid::Uuid;

pub(crate) const THREAD: &str = "865572aa-8734-49de-b8b9-04a9cd2fbbce";
pub(crate) const KEY: &str = "05880aa6-cc66-436a-9914-1155342dd6af";
pub(crate) const ROTATED_KEY: &str = "9ef8c1bc-ddcd-4ec2-935d-15765886609b";
pub(crate) const URL: &str = "http://127.0.0.1:12345/abcdefghijklmnopqrstuvwxyzA/workflow";
pub(crate) const ROTATED_URL: &str = "http://127.0.0.1:54321/abcdefghijklmnopqrstuvwxyzB/workflow";
pub(crate) const URI: &str = "ui://workflow-dag/panel.html";
pub(crate) const FIRST_MAIN: &str = "<main>first workflow</main>";
pub(crate) const NEXT_MAIN: &str = "<main>next workflow</main>";
const BINARY: &str = if cfg!(windows) {
    "workflow-mcp.exe"
} else {
    "workflow-mcp"
};

pub(crate) struct Client {
    home: PathBuf,
    pub(crate) directory: PathBuf,
    process: Child,
    input: ChildStdin,
    pub(crate) output: Receiver<Value>,
    id: u64,
}

impl Client {
    pub(crate) fn start() -> Self {
        let home = std::env::temp_dir().join(format!("workflow-mcp-{}", Uuid::new_v4()));
        let codex = home.join(".codex");
        let directory = codex.join("workflow-panels").join(THREAD);
        let templates = codex.join("skills/workflow-panel/scripts");
        fs::create_dir_all(&directory).unwrap();
        fs::create_dir_all(&templates).unwrap();
        fs::write(
            templates.join("workflow.html"),
            "<body><!-- workflow --></body>",
        )
        .unwrap();
        let binary = home.join(BINARY);
        fs::copy(env!("CARGO_BIN_EXE_workflow-mcp"), &binary).unwrap();
        fs::write(home.join("panel.js"), r#"window.bridge = '$& </script>'"#).unwrap();
        atomic_write(
            &directory.join("viewer.json"),
            &json!({"url": URL, "panelKey": KEY}).to_string(),
        );
        atomic_write(
            &directory.join("workflow.html"),
            &format!("<html>{FIRST_MAIN}</html>"),
        );
        let (process, input, output) = Self::spawn(&home);
        Self {
            home,
            directory,
            process,
            input,
            output,
            id: 0,
        }
    }

    fn spawn(home: &Path) -> (Child, ChildStdin, Receiver<Value>) {
        let mut process = Command::new(home.join(BINARY))
            .env("HOME", home)
            .env("CODEX_HOME", home.join(".codex"))
            .env("USERPROFILE", home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let input = process.stdin.take().unwrap();
        let stdout = process.stdout.take().unwrap();
        let (sender, output) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let reply = serde_json::from_str(&line.unwrap()).unwrap();
                if sender.send(reply).is_err() {
                    break;
                }
            }
        });
        (process, input, output)
    }

    pub(crate) fn restart(&mut self) {
        self.process.kill().unwrap();
        self.process.wait().unwrap();
        (self.process, self.input, self.output) = Self::spawn(&self.home);
    }

    pub(crate) fn request(&mut self, method: &str, params: Value) -> u64 {
        self.id += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": self.id, "method": method, "params": params}));
        self.id
    }

    pub(crate) fn send(&mut self, message: &Value) {
        writeln!(self.input, "{message}").unwrap();
        self.input.flush().unwrap();
    }

    fn receive(&self, id: u64) -> Value {
        let response = self.output.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(response["id"], id, "unexpected response order: {response}");
        assert_eq!(response["jsonrpc"], "2.0");
        response
    }

    pub(crate) fn rpc(&mut self, method: &str, params: Value) -> Value {
        let id = self.request(method, params);
        let response = self.receive(id);
        assert!(
            response.get("result").is_some(),
            "expected result: {response}"
        );
        response["result"].clone()
    }

    pub(crate) fn tool(&mut self, name: &str, arguments: Value) -> Value {
        self.rpc("tools/call", json!({"name": name, "arguments": arguments}))
    }

    pub(crate) fn reopen(&mut self, url: &str) -> Value {
        self.tool(
            "open_workflow",
            json!({"threadId": THREAD, "viewerUrl": url, "reopen": true}),
        )
    }

    pub(crate) fn open(&mut self, url: &str) -> Value {
        self.tool(
            "open_workflow",
            json!({"threadId": THREAD, "viewerUrl": url}),
        )
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        drop(self.process.kill());
        self.process.wait().unwrap();
        fs::remove_dir_all(&self.home).unwrap();
    }
}

pub(crate) fn atomic_write(path: &Path, text: &str) {
    let temporary = path.with_extension("next");
    fs::write(&temporary, text).unwrap();
    fs::rename(temporary, path).unwrap();
}

pub(crate) fn observe(run: &Value, after: Option<&Value>) -> Value {
    let mut args = run.clone();
    args["observed"] = json!({"mode": "fullscreen", "running": [1], "done": 0, "scroll": 0});
    if let Some(after) = after {
        args["after"] = after.clone();
    }
    args
}
