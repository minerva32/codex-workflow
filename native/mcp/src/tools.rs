use std::sync::LazyLock;

use regex::Regex;
use serde::Deserialize;
use serde_json::value::{RawValue, to_raw_value};
use serde_json::{Value, json};

use crate::schema::{self, Field, POSITIVE, Pattern, Rule};

const UUID: Pattern = Pattern {
    text: "^([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[1-8][0-9a-fA-F]{3}-[89abAB][0-9a-fA-F]{3}-[0-9a-fA-F]{12}|00000000-0000-0000-0000-000000000000|ffffffff-ffff-ffff-ffff-ffffffffffff)$",
    regex: &UUID_REGEX,
    format: Some("uuid"),
};
const VIEWER: Pattern = Pattern {
    text: r"^http:\/\/127\.0\.0\.1:[0-9]{1,5}\/[A-Za-z0-9_-]{27}\/workflow$",
    regex: &VIEWER_REGEX,
    format: None,
};
const HASH: Pattern = Pattern {
    text: "^[a-f0-9]{64}$",
    regex: &HASH_REGEX,
    format: None,
};
static UUID_REGEX: LazyLock<Regex> = LazyLock::new(|| compile(UUID.text));
static VIEWER_REGEX: LazyLock<Regex> = LazyLock::new(|| compile(VIEWER.text));
static HASH_REGEX: LazyLock<Regex> = LazyLock::new(|| compile(HASH.text));

fn compile(pattern: &str) -> Regex {
    #[expect(
        clippy::expect_used,
        reason = "the three patterns are crate-owned constants"
    )]
    Regex::new(pattern).expect("valid tool schema pattern")
}

const THREAD_ID: Field = Field::required("threadId", Rule::Pattern(UUID));
const VIEWER_URL: Field = Field::required("viewerUrl", Rule::Pattern(VIEWER));
const PANEL_KEY: Field = Field::required("panelKey", Rule::Pattern(UUID));
const PANEL_ID: Field = Field::required("panelId", Rule::Pattern(UUID));
const NONNEGATIVE: Rule = Rule::Integer { positive: false };

const OBSERVED: &[Field] = &[
    Field::optional("mode", Rule::Enum(&["inline", "fullscreen", "pip"])),
    Field::optional("selected", POSITIVE),
    Field::optional(
        "selectedState",
        Rule::Enum(&[
            "pending",
            "in_progress",
            "verifying",
            "completed",
            "failed",
            "blocked",
            "cancelled",
        ]),
    ),
    Field::optional("attempt", POSITIVE),
    Field::optional("inspector", Rule::Enum(&["progress", "result"])),
    Field::required("running", Rule::Steps),
    Field::optional("moving", Rule::Steps),
    Field::optional("settled", Rule::Steps),
    Field::required("done", NONNEGATIVE),
    Field::required("scroll", NONNEGATIVE),
];

const OPEN: &[Field] = &[
    THREAD_ID,
    VIEWER_URL,
    Field::optional("reopen", Rule::Boolean),
];
const READ: &[Field] = &[
    THREAD_ID,
    VIEWER_URL,
    PANEL_KEY.as_optional(),
    PANEL_ID.as_optional(),
    Field::required("observed", Rule::Object(OBSERVED)),
    Field::optional("after", Rule::Pattern(HASH)),
];
const RELEASE: &[Field] = &[THREAD_ID, VIEWER_URL, PANEL_KEY, PANEL_ID];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Run {
    pub(crate) thread_id: String,
    pub(crate) viewer_url: String,
    pub(crate) panel_key: Option<String>,
    pub(crate) panel_id: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct OpenArgs {
    #[serde(flatten)]
    pub(crate) run: Run,
    #[serde(default)]
    pub(crate) reopen: bool,
}

#[derive(Deserialize)]
pub(crate) struct ReadArgs {
    #[serde(flatten)]
    pub(crate) run: Run,
    pub(crate) observed: Value,
    pub(crate) after: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReleaseArgs {
    pub(crate) thread_id: String,
    pub(crate) viewer_url: String,
    pub(crate) panel_key: String,
    pub(crate) panel_id: String,
}

pub(crate) enum Call {
    Open(OpenArgs),
    Read(ReadArgs),
    Release(ReleaseArgs),
}

#[derive(Clone, Copy)]
pub(crate) enum Tool {
    Open,
    Read,
    Release,
}

impl Tool {
    const ALL: [Self; 3] = [Self::Open, Self::Read, Self::Release];

    pub(crate) fn find(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tool| tool.name() == name)
    }

    pub(crate) fn list() -> &'static RawValue {
        static LIST: LazyLock<Box<RawValue>> = LazyLock::new(|| {
            #[expect(
                clippy::expect_used,
                reason = "the tool list is built from serializable JSON values"
            )]
            to_raw_value(&json!({"tools": Tool::ALL.map(Tool::description)}))
                .expect("serializable tool list")
        });
        &LIST
    }

    pub(crate) fn call(self, args: Option<&Value>) -> Result<Call, String> {
        let normalized = schema::validate(self.fields(), args).map_err(|issues| {
            format!(
                "Input validation error: Invalid arguments for tool {}: {issues}",
                self.name()
            )
        })?;
        match self {
            Self::Open => serde_json::from_value(normalized).map(Call::Open),
            Self::Read => serde_json::from_value(normalized).map(Call::Read),
            Self::Release => serde_json::from_value(normalized).map(Call::Release),
        }
        .map_err(|error| error.to_string())
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Open => "open_workflow",
            Self::Read => "read_workflow_snapshot",
            Self::Release => "release_workflow_panel",
        }
    }

    const fn fields(self) -> &'static [schema::Field] {
        match self {
            Self::Open => OPEN,
            Self::Read => READ,
            Self::Release => RELEASE,
        }
    }

    fn description(self) -> Value {
        let app_annotations = json!({
            "destructiveHint": false, "idempotentHint": true, "openWorldHint": false,
        });
        let (title, annotations, meta) = match self {
            Self::Open => (
                "WorkFlow",
                json!({"readOnlyHint": true, "destructiveHint": false, "openWorldHint": false}),
                json!({
                    "ui": {"resourceUri": crate::resource::URI, "visibility": ["model"]},
                    "openai/ui": {"preferredModelDisplayMode": "fullscreen"},
                    "ui/resourceUri": crate::resource::URI,
                }),
            ),
            Self::Read => (
                "WorkFlow 상태 갱신",
                app_annotations,
                json!({"ui": {"visibility": ["app"]}}),
            ),
            Self::Release => (
                "WorkFlow 탭 닫기",
                app_annotations,
                json!({"ui": {"visibility": ["app"]}}),
            ),
        };
        let mut tool = json!({
            "name": self.name(), "title": title, "inputSchema": schema::input_schema(self.fields()),
            "annotations": annotations, "_meta": meta,
        });
        if matches!(self, Self::Open) {
            tool["description"] = json!(
                "Open this chat's WorkFlow tab automatically only when the workflow script returns openPanel: true. Pass reopen: true only when the user explicitly requests opening it again. Existing tabs update from snapshots."
            );
        }
        tool
    }
}

pub(crate) fn error(message: impl std::fmt::Display) -> Value {
    json!({"content": [{"type": "text", "text": message.to_string()}], "isError": true})
}
