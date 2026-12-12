use serde::Serialize;
use serde_json::value::RawValue;
use serde_json::{Value, json};

use crate::{resource, schema, tools::Tool};

const CURRENT_PROTOCOL: &str = "2025-11-25";

pub(crate) enum Message {
    Request {
        id: Value,
        command: Result<Command, Value>,
    },
    Cancel(Value),
}

pub(crate) enum Command {
    Immediate(Value),
    Static(&'static RawValue),
    Resource,
    Tool(Result<crate::tools::Call, String>),
}

#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum Response<'a> {
    Json(Value),
    Raw {
        jsonrpc: &'static str,
        id: Value,
        result: &'a RawValue,
    },
}

impl Message {
    pub(crate) fn parse(frame: Value) -> Option<Self> {
        let method = frame.get("method")?.as_str()?;
        if frame.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return None;
        }
        let params = frame.get("params");
        let Some(id) = frame.get("id") else {
            if method == "notifications/cancelled" {
                let id = params?.get("requestId").filter(|id| valid_id(id))?;
                return Some(Self::Cancel(id.clone()));
            }
            return None;
        };
        if !valid_id(id) || params.is_some_and(|value| !value.is_object()) {
            return None;
        }
        Some(Self::Request {
            id: id.clone(),
            command: Command::parse(method, params),
        })
    }
}

impl Command {
    fn parse(method: &str, params: Option<&Value>) -> Result<Self, Value> {
        let args = params.unwrap_or(&Value::Null);
        match method {
            "initialize" => initialize(args).map(Self::Immediate),
            "ping" => Ok(Self::Immediate(json!({}))),
            "tools/list" => Ok(Self::Static(Tool::list())),
            "resources/list" => Ok(Self::Immediate(resource::list())),
            "resources/templates/list" => Ok(Self::Immediate(json!({"resourceTemplates": []}))),
            "resources/read" => match args.get("uri").and_then(Value::as_str) {
                Some(resource::URI) => Ok(Self::Resource),
                Some(uri) => Err(
                    json!({"code": -32602, "message": format!("Resource not found: {uri}"), "data": {"uri": uri}}),
                ),
                None => Err(error(
                    -32603,
                    format_issues(&[issue(args, "uri", "string", Value::is_string)]),
                )),
            },
            "tools/call" => call(args),
            _ => Err(error(-32601, "Method not found")),
        }
    }
}

fn valid_id(value: &Value) -> bool {
    value.is_string() || value.is_number()
}

fn initialize(args: &Value) -> Result<Value, Value> {
    let issues = [
        issue(args, "protocolVersion", "string", Value::is_string),
        issue(args, "capabilities", "object", Value::is_object),
        issue(args, "clientInfo", "object", Value::is_object),
    ];
    if issues.iter().any(Option::is_some) {
        return Err(error(-32603, format_issues(&issues)));
    }
    let version = match args.get("protocolVersion").and_then(Value::as_str) {
        Some(version @ ("2024-11-05" | "2025-03-26" | "2025-06-18" | CURRENT_PROTOCOL)) => version,
        _ => CURRENT_PROTOCOL,
    };
    Ok(json!({
        "protocolVersion": version,
        "capabilities": {"resources": {"listChanged": true}, "tools": {"listChanged": true}},
        "serverInfo": {"name": "workflow_dag", "version": env!("CARGO_PKG_VERSION")},
    }))
}

fn call(args: &Value) -> Result<Command, Value> {
    let issues = [
        issue(args, "name", "string", Value::is_string),
        args.get("arguments")
            .and_then(|_| issue(args, "arguments", "record", Value::is_object)),
    ];
    if issues.iter().any(Option::is_some) {
        return Err(error(
            -32602,
            format!("Invalid tools/call request: {}", format_issues(&issues)),
        ));
    }
    let name = args.get("name").and_then(Value::as_str).unwrap_or_default();
    let tool = Tool::find(name).ok_or_else(|| error(-32602, format!("Tool {name} not found")))?;
    Ok(Command::Tool(tool.call(args.get("arguments"))))
}

fn issue(args: &Value, name: &str, expected: &str, check: fn(&Value) -> bool) -> Option<Value> {
    let value = args.get(name);
    if value.is_some_and(check) {
        return None;
    }
    Some(json!({
        "expected": expected, "code": "invalid_type", "path": ["params", name],
        "message": format!("Invalid input: expected {expected}, received {}", schema::value_type(value)),
    }))
}

fn format_issues(issues: &[Option<Value>]) -> String {
    serde_json::to_string_pretty(&issues.iter().flatten().collect::<Vec<_>>()).unwrap_or_default()
}

pub(crate) fn error(code: i32, message: impl ToString) -> Value {
    json!({"code": code, "message": message.to_string()})
}

pub(crate) fn response(id: Value, reply: Result<Value, Value>) -> Response<'static> {
    Response::Json(match reply {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        Err(error) => json!({"jsonrpc": "2.0", "id": id, "error": error}),
    })
}
