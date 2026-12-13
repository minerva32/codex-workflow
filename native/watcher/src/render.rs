use std::borrow::Cow;
use std::env;
use std::fmt::{self, Write as _};
use std::fs;
use std::io::ErrorKind;

use anyhow::Result;

use crate::model::{Continuity, Plan, Status};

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
    let bytes = text.as_bytes();
    let Some(first) = bytes
        .iter()
        .position(|byte| matches!(byte, b'&' | b'<' | b'>' | b'"' | b'\''))
    else {
        return Cow::Borrowed(text);
    };
    let mut output = String::with_capacity(text.len() + 8);
    let mut start = 0;
    let mut index = first;
    while index < bytes.len() {
        let replacement = match bytes[index] {
            b'&' => "&amp;",
            b'<' => "&lt;",
            b'>' => "&gt;",
            b'"' => "&quot;",
            b'\'' => "&#x27;",
            _ => {
                index += 1;
                continue;
            }
        };
        output.push_str(&text[start..index]);
        output.push_str(replacement);
        index += 1;
        start = index;
    }
    output.push_str(&text[start..]);
    Cow::Owned(output)
}

struct AuthoredOutput<'a> {
    html: String,
    authored: Option<u128>,
    responds_to: Option<&'a str>,
}

impl fmt::Write for AuthoredOutput<'_> {
    fn write_str(&mut self, chunk: &str) -> fmt::Result {
        if let Some(authored) = self.authored
            && let Some((head, tail)) = chunk.split_once("<main>")
        {
            self.html.push_str(head);
            write!(self.html, "<main>\n  <!-- WorkFlow plan: {authored} -->")?;
            if let Some(id) = self.responds_to {
                write!(self.html, "\n  <!-- WorkFlow request: {id} -->")?;
            }
            self.html.push_str(tail);
            self.authored = None;
        } else {
            self.html.push_str(chunk);
        }
        Ok(())
    }
}

fn assemble(
    template: &str,
    main: fmt::Arguments<'_>,
    main_bytes: usize,
    authored: u128,
    responds_to: Option<&str>,
) -> Result<String> {
    let mut parts = template.split("<!-- workflow -->");
    let mut output = AuthoredOutput {
        html: String::with_capacity(template.len() + main_bytes + 64),
        authored: Some(authored),
        responds_to,
    };
    output.write_str(parts.next().unwrap_or_default())?;
    if let Some(second) = parts.next() {
        if let Some(third) = parts.next() {
            // Custom templates can repeat the graph. Format it once in that case.
            let mut buffer = String::with_capacity(main_bytes);
            buffer.write_fmt(main)?;
            for part in [second, third].into_iter().chain(parts) {
                output.write_str(&buffer)?;
                output.write_str(part)?;
            }
        } else {
            // The embedded template emits its opening <main> in one literal.
            output.write_fmt(main)?;
            output.write_str(second)?;
        }
    }
    Ok(output.html)
}

struct Rows<'a>(&'a [String]);

impl fmt::Display for Rows<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, nodes) in self.0.iter().enumerate() {
            let wave = index + 1;
            write!(
                f,
                r#"<section class="lane" aria-labelledby="wave-{wave}">
  <h2 id="wave-{wave}">Wave {wave}</h2>
  <ul>{nodes}</ul>
</section>"#
            )?;
        }
        Ok(())
    }
}

pub(crate) fn render(plan: &Plan, template: &str, authored: u128) -> Result<String> {
    let handoffs = if plan.handoffs.is_empty() {
        String::new()
    } else {
        format!(
            r#" data-handoffs="{}""#,
            escape(&serde_json::to_string(&plan.handoffs)?)
        )
    };
    let step_count = plan.steps.len();
    let (mut completed, mut running) = (0usize, 0usize);
    for step in &plan.steps {
        if step.status == Status::Completed {
            completed += 1;
        } else if step.status.active() {
            running += 1;
        }
    }
    let mut progress = format!("{completed} / {step_count} 완료");
    if running > 0 {
        progress = format!("{running}개 실행 중 · {progress}");
    }
    let mut lanes = Vec::new();
    let mut waves = Vec::with_capacity(step_count);
    let mut names: Vec<Cow<'_, str>> = Vec::with_capacity(step_count);
    // Stamp each prerequisite with the 1-based step number to deduplicate without per-step HashSets.
    let mut seen = vec![0usize; step_count];
    let mut after = String::new();
    let mut upstream = String::new();
    let mut relation = String::new();
    let mut described_by = String::new();
    let mut state_buf = String::new();
    let mut label_buf = String::new();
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

        after.clear();
        upstream.clear();
        for &dep in step.after() {
            if seen[dep - 1] == number {
                continue;
            }
            seen[dep - 1] = number;
            if !after.is_empty() {
                after.push(' ');
                upstream.push_str(", ");
            }
            write!(after, "{dep}")?;
            upstream.push_str(&names[dep - 1]);
        }
        relation.clear();
        described_by.clear();
        if !upstream.is_empty() {
            write!(
                relation,
                r#"<span id="after-{number}" class="sr-only">선행 작업: {upstream}</span>"#
            )?;
            write!(described_by, r#" aria-describedby="after-{number}""#)?;
        }

        let status = step.status;
        let attempt = step.attempt();
        let state = if attempt.get() > 1 && (status.active() || status == Status::Pending) {
            state_buf.clear();
            state_buf.push_str("재작업 · ");
            state_buf.push_str(status.label());
            state_buf.as_str()
        } else {
            status.label()
        };
        let nickname = step.assignee.as_deref().unwrap_or_default();
        let task = step
            .assignee_task
            .as_deref()
            .filter(|name| !name.is_empty())
            .unwrap_or(nickname);
        let label = if !nickname.is_empty() && nickname != task {
            label_buf.clear();
            label_buf.push_str(task);
            label_buf.push_str(" (");
            label_buf.push_str(nickname);
            label_buf.push(')');
            label_buf.as_str()
        } else {
            task
        };
        let history_json;
        let history = match step.history.as_deref() {
            Some(entries) if !entries.is_empty() => {
                history_json = serde_json::to_string(entries)?;
                escape(&history_json)
            }
            _ => Cow::Borrowed("[]"),
        };
        let name = escape(&step.name);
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
            history = history,
            continuity = step.continuity.map_or("", Continuity::attr),
            described_by = described_by,
            name = name,
            state = state,
            status = status.class(),
            assignee_label = escape(label),
            assignee_task = escape(task),
            relation = relation,
        )?;
        names.push(name);
    }

    drop(names);
    let lane_count = lanes.len();
    let lane_bytes: usize = lanes.iter().map(|nodes| nodes.len() + 112).sum();
    let title = escape(&plan.title);
    let main_bytes =
        lane_bytes + include_str!("markup/main.html").len() + title.len() + progress.len();
    assemble(
        template,
        format_args!(
            include_str!("markup/main.html"),
            title = title,
            step_count = step_count,
            lane_count = lane_count,
            completed = completed,
            progress = progress,
            handoffs = handoffs,
            rows = Rows(&lanes),
        ),
        main_bytes,
        authored,
        plan.responds_to(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_plan() -> Result<Plan> {
        let plan: Plan = serde_json::from_value(json!({
            "title": "검증 <&> \"계획\" '단위'",
            "steps": [
                {
                    "name": "",
                    "status": "completed",
                    "assignee": "Alpha <1>",
                    "assignee_task": "alpha_task",
                    "detail": "a & b",
                    "result": "\"ok\""
                },
                {
                    "name": "두번째 <&> '단계'",
                    "status": "in_progress",
                    "after": [1, 1],
                    "attempt": 2,
                    "assignee": "Beta",
                    "assignee_task": "beta_task",
                    "progress": "진행 <50%>",
                    "history": [{
                        "attempt": 1,
                        "state": "실패",
                        "assignee": "Alpha <1>",
                        "assignee_task": "alpha_task",
                        "summary": "오류 <&> \"재시도\""
                    }]
                },
                {
                    "name": "마무리",
                    "status": "pending",
                    "after": [2, 1, 2],
                    "history": []
                }
            ]
        }))?;
        plan.validate()?;
        Ok(plan)
    }

    #[test]
    fn injects_plan_timestamp_and_escapes_identically_on_default_and_custom_templates() -> Result<()>
    {
        let plan = sample_plan()?;
        let authored = 1_765_512_345_678_901_234u128;
        let comment = format!("<main>\n  <!-- WorkFlow plan: {authored} -->");

        let default_html = render(&plan, TEMPLATE, authored)?;
        assert_eq!(default_html.matches(&comment).count(), 1);
        assert!(default_html.contains("data-after=\"1\""));
        assert!(default_html.contains("data-after=\"2 1\""));
        assert!(default_html.contains("data-history=\"[]\""));
        assert!(default_html.contains("재작업 · 진행 중"));
        assert!(default_html.contains("beta_task (Beta)"));
        assert!(default_html.contains("선행 작업: 두번째 &lt;&amp;&gt; &#x27;단계&#x27;, "));
        // Step 2 depends only on step 1 whose name is empty, so no sr-only relation is emitted.
        assert!(!default_html.contains("id=\"after-2\""));
        assert!(default_html.contains("id=\"after-3\""));

        let custom_before = render(
            &plan,
            "<html><body><main>Lead</main><!-- workflow --></body></html>",
            authored,
        )?;
        assert!(custom_before.starts_with(&format!("<html><body>{comment}Lead</main>\n<main>\n")));
        assert_eq!(custom_before.matches(&comment).count(), 1);

        let custom_after = render(
            &plan,
            "<html><body><!-- workflow --><main>Trail</main></body></html>",
            authored,
        )?;
        assert_eq!(custom_after.matches(&comment).count(), 1);
        assert!(custom_after.ends_with("<main>Trail</main></body></html>"));

        let custom_two = render(
            &plan,
            "<div><!-- workflow --></div><div><!-- workflow --></div>",
            authored,
        )?;
        assert_eq!(custom_two.matches(&comment).count(), 1);
        assert_eq!(custom_two.matches("<main>").count(), 2);

        let standalone = render(&plan, "<!-- workflow -->", authored)?;
        let unauthored = standalone.replacen(&comment, "<main>", 1);
        assert_eq!(
            render(
                &plan,
                "Before<!-- workflow -->Between<main><!-- workflow --><!-- workflow -->After",
                authored,
            )?,
            format!("Before{standalone}Between<main>{unauthored}{unauthored}After")
        );

        let no_marker_with_main = render(&plan, "<html><main>Static</main></html>", authored)?;
        assert_eq!(
            no_marker_with_main,
            format!("<html>{comment}Static</main></html>")
        );

        let no_marker_plain = render(&plan, "<html>Plain</html>", authored)?;
        assert_eq!(no_marker_plain, "<html>Plain</html>");

        Ok(())
    }

    #[test]
    fn publishes_a_matching_request_receipt_without_permitting_markup() -> Result<()> {
        let plan: Plan = serde_json::from_value(json!({
            "title": "Steer",
            "responds_to": "receipt_2-Z",
            "steps": [{"name": "Review", "status": "verifying"}]
        }))?;
        let html = render(&plan, "<body><!-- workflow --></body>", 12)?;
        assert!(
            html.contains("<!-- WorkFlow plan: 12 -->\n  <!-- WorkFlow request: receipt_2-Z -->")
        );
        let unsafe_plan: Plan = serde_json::from_value(json!({
            "title": "Steer",
            "responds_to": "x --> <script>",
            "steps": [{"name": "Review", "status": "verifying"}]
        }))?;
        let html = render(&unsafe_plan, "<body><!-- workflow --></body>", 13)?;
        assert!(!html.contains("WorkFlow request:"));
        Ok(())
    }

    #[test]
    fn renders_and_validates_optional_continuity_on_steps_and_history() -> Result<()> {
        let plan: Plan = serde_json::from_value(json!({
            "title": "Continuity",
            "steps": [
                {
                    "name": "First",
                    "status": "completed",
                    "continuity": "reused"
                },
                {
                    "name": "Second",
                    "status": "in_progress",
                    "after": [1],
                    "attempt": 2,
                    "continuity": "replaced",
                    "history": [{
                        "attempt": 1,
                        "state": "실패",
                        "assignee": "alpha",
                        "assignee_task": "alpha",
                        "summary": "first failed",
                        "continuity": "reused"
                    }]
                },
                {
                    "name": "Third",
                    "status": "pending",
                    "after": [2]
                }
            ]
        }))?;
        plan.validate()?;
        let html = render(&plan, "<body><!-- workflow --></body>", 21)?;
        assert_eq!(html.matches(r#"data-continuity="reused""#).count(), 1);
        assert_eq!(html.matches(r#"data-continuity="replaced""#).count(), 1);
        assert!(html.contains("&quot;continuity&quot;:&quot;reused&quot;"));
        assert!(!html.contains(r#"data-continuity="""#));

        for invalid in [json!("fresh"), json!(""), json!(null), json!(1)] {
            assert!(
                serde_json::from_value::<Plan>(json!({
                    "title": "Invalid step continuity",
                    "steps": [{"name": "A", "status": "pending", "continuity": invalid}]
                }))
                .is_err()
            );
            assert!(
                serde_json::from_value::<Plan>(json!({
                    "title": "Invalid history continuity",
                    "steps": [{
                        "name": "A",
                        "status": "pending",
                        "history": [{
                            "attempt": 1,
                            "state": "실패",
                            "assignee": "",
                            "assignee_task": "",
                            "summary": "",
                            "continuity": invalid
                        }]
                    }]
                }))
                .is_err()
            );
        }
        Ok(())
    }
}
