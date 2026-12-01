use std::borrow::Cow;
use std::collections::HashSet;
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::io::ErrorKind;

use anyhow::Result;

use crate::model::{Plan, Status};

const TEMPLATE: &str = include_str!("../../../skills/workflow-panel/scripts/workflow.html");

pub(crate) fn template() -> Result<Cow<'static, str>> {
    if let Some(path) = env::var_os("WORKFLOW_TEMPLATE").filter(|path| !path.is_empty()) {
        return Ok(Cow::Owned(fs::read_to_string(path)?));
    }
    let adjacent = env::current_exe()?.with_file_name("workflow.html");
    match fs::read_to_string(adjacent) {
        Ok(template) => Ok(Cow::Owned(template)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(Cow::Borrowed(TEMPLATE)),
        Err(error) => Err(error.into()),
    }
}

fn escape(text: &str) -> Cow<'_, str> {
    if !text.contains(['&', '<', '>', '"', '\'']) {
        return Cow::Borrowed(text);
    }
    let mut output = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '"' => output.push_str("&quot;"),
            '\'' => output.push_str("&#x27;"),
            _ => output.push(character),
        }
    }
    Cow::Owned(output)
}

pub(crate) fn render(plan: &Plan, template: &str) -> Result<String> {
    let step_count = plan.steps.len();
    let completed = plan
        .steps
        .iter()
        .filter(|step| step.status == Status::Completed)
        .count();
    let running = plan
        .steps
        .iter()
        .filter(|step| step.status.active())
        .count();
    let mut progress = format!("{completed} / {step_count} 완료");
    if running > 0 {
        progress = format!("{running}개 실행 중 · {progress}");
    }
    let mut lanes = Vec::new();
    let mut waves = Vec::with_capacity(step_count);
    for (index, step) in plan.steps.iter().enumerate() {
        let number = index + 1;
        let wave = step
            .after()
            .iter()
            .map(|&n| waves[n - 1] + 1)
            .max()
            .unwrap_or(0);
        waves.push(wave);
        if wave == lanes.len() {
            lanes.push(String::new());
        }

        let mut seen = HashSet::new();
        let dependencies: Vec<_> = step
            .after()
            .iter()
            .copied()
            .filter(|n| seen.insert(*n))
            .collect();
        let after = dependencies
            .iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join(" ");
        let upstream = dependencies
            .iter()
            .map(|&n| escape(&plan.steps[n - 1].name))
            .collect::<Vec<_>>()
            .join(", ");
        let (relation, described_by) = if upstream.is_empty() {
            (String::new(), String::new())
        } else {
            (
                format!(
                    r#"<span id="after-{number}" class="sr-only">선행 작업: {upstream}</span>"#
                ),
                format!(r#" aria-describedby="after-{number}""#),
            )
        };

        let status = step.status;
        let attempt = step.attempt();
        let prefix = if attempt.get() > 1 && (status.active() || status == Status::Pending) {
            "재작업 · "
        } else {
            ""
        };
        let state = format!("{prefix}{}", status.label());
        let nickname = step.assignee.as_deref().unwrap_or_default();
        let task = step
            .assignee_task
            .as_deref()
            .filter(|name| !name.is_empty())
            .unwrap_or(nickname);
        let label = if !nickname.is_empty() && nickname != task {
            Cow::Owned(format!("{task} ({nickname})"))
        } else {
            Cow::Borrowed(task)
        };
        let history = serde_json::to_string(step.history.as_deref().unwrap_or_default())?;
        write!(
            lanes[wave],
            include_str!("markup/node.html"),
            number = number,
            wave = wave,
            attempt = attempt,
            after = after,
            detail = escape(step.detail.as_deref().unwrap_or_default()),
            progress_text = escape(step.progress.as_deref().unwrap_or_default()),
            result_text = escape(step.result.as_deref().unwrap_or_default()),
            history = escape(&history),
            described_by = described_by,
            name = escape(&step.name),
            state = state,
            status = status.class(),
            assignee_label = escape(&label),
            assignee_task = escape(task),
            relation = relation,
        )?;
    }

    let lane_count = lanes.len();
    let mut rows = String::new();
    for (index, nodes) in lanes.iter().enumerate() {
        let wave = index + 1;
        write!(
            rows,
            r#"<section class="lane" aria-labelledby="wave-{wave}">
  <h2 id="wave-{wave}">Wave {wave}</h2>
  <ul>{nodes}</ul>
</section>"#
        )?;
    }

    let main = format!(
        include_str!("markup/main.html"),
        title = escape(&plan.title),
        step_count = step_count,
        lane_count = lane_count,
        completed = completed,
        progress = progress,
        rows = rows,
    );
    Ok(template.replace("<!-- workflow -->", &main))
}
