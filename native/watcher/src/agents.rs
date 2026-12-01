use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::num::NonZeroU64;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use serde::Serialize;
use serde_json::value::RawValue;

use crate::model::{Plan, Status, Step};
use crate::reports::{AgentReport, ReportCache};
use crate::transcript::{Activity, AgentItem, ItemKind, Sessions};

pub(crate) struct Agents {
    workers: HashMap<String, usize>,
    accepted: HashMap<usize, TrackedChild>,
    seen: HashSet<String>,
    sessions: Sessions,
    reports: PathBuf,
}

pub(crate) struct ActivityRecord<'a> {
    pub(crate) item: &'a RawValue,
    pub(crate) timestamp: Option<&'a RawValue>,
}

struct TrackedChild {
    id: String,
    retry_nickname: Option<Instant>,
    report: ReportCache,
}

#[derive(Serialize)]
pub(crate) struct Lifecycle<'a> {
    agent: Cow<'a, str>,
    status: Status,
    timestamp: Option<&'a RawValue>,
}

impl Agents {
    pub(crate) fn new(
        workers: HashMap<String, usize>,
        sessions: Sessions,
        reports: PathBuf,
    ) -> Self {
        Self {
            workers,
            sessions,
            reports,
            accepted: HashMap::new(),
            seen: HashSet::new(),
        }
    }

    pub(crate) fn apply<'a>(
        &mut self,
        record: ActivityRecord<'a>,
        plan: &mut Plan,
    ) -> Result<Option<Lifecycle<'a>>> {
        let Ok(item) = serde_json::from_str::<AgentItem<'a>>(record.item.get()) else {
            return Ok(None);
        };
        let Some(ActivityEvent {
            agent,
            child,
            mut status,
        }) = ActivityEvent::from_item(item)
        else {
            return Ok(None);
        };
        let Some(&index) = self.workers.get(agent.as_ref()) else {
            return Ok(None);
        };
        let step = &mut plan.steps[index];
        if status == Status::InProgress && !step.status.active() && !self.seen.contains(&*child) {
            let task = agent
                .rsplit('/')
                .next()
                .context("Missing agent task name")?;
            let tracking = TrackedChild::start(step, &child, task, self)?;
            self.seen.insert(child.into_owned());
            self.accepted.insert(index, tracking);
        } else if let Some(tracking) = self
            .accepted
            .get_mut(&index)
            .filter(|tracking| status.terminal() && tracking.id == child && step.status.active())
        {
            if tracking.retry_nickname.take().is_some()
                && let Some(nickname) = self.sessions.nickname(&child)
            {
                step.assignee = Some(nickname);
            }
            status = terminal_status(step, status, tracking.report.get()?);
        } else {
            return Ok(None);
        }
        step.status = status;
        Ok(Some(Lifecycle {
            agent,
            status,
            timestamp: record.timestamp,
        }))
    }
    pub(crate) fn refresh_reports(&mut self, plan: &mut Plan) -> Result<bool> {
        let mut changed = false;
        for (&index, tracking) in &mut self.accepted {
            let step = &mut plan.steps[index];
            if !step.status.active() {
                continue;
            }
            if tracking
                .retry_nickname
                .is_some_and(|at| Instant::now() >= at)
            {
                if let Some(nickname) = self.sessions.nickname(&tracking.id) {
                    step.assignee = Some(nickname);
                    tracking.retry_nickname = None;
                    changed = true;
                } else {
                    tracking.retry_nickname = Some(Instant::now() + Duration::from_secs(1));
                }
            }
            let report = tracking.report.get()?;
            if let Some(progress) = &report.progress
                && Some(progress) != step.progress.as_ref()
            {
                step.progress = Some(progress.clone());
                changed = true;
            }
            if let Some(phase) = report.phase.filter(|phase| phase.active())
                && phase != step.status
            {
                step.status = phase;
                changed = true;
            }
        }
        Ok(changed)
    }

    pub(crate) fn settled(&self, plan: &Plan) -> bool {
        self.workers
            .values()
            .all(|&index| plan.steps[index].status.terminal())
    }

    pub(crate) fn block_unresolved(&self, plan: &mut Plan) {
        for &index in self.workers.values() {
            let step = &mut plan.steps[index];
            if !step.status.terminal() {
                step.status = Status::Blocked;
                step.detail = Some("추적이 종료되어 완료 상태를 확인하지 못했습니다.".to_owned());
            }
        }
    }
}

struct ActivityEvent<'a> {
    agent: Cow<'a, str>,
    child: Cow<'a, str>,
    status: Status,
}

impl<'a> ActivityEvent<'a> {
    fn from_item(item: AgentItem<'a>) -> Option<Self> {
        if item.item_type != Some(ItemKind::SubAgentActivity) {
            return None;
        }
        let status = match item.kind? {
            Activity::Started => Status::InProgress,
            Activity::Completed => Status::Completed,
            Activity::Failed => Status::Failed,
            Activity::Interrupted | Activity::Cancelled => Status::Cancelled,
            Activity::Other => return None,
        };
        let agent = item.agent_path?;
        let child = item.agent_thread_id.filter(|child| !child.is_empty())?;
        Some(Self {
            agent,
            child,
            status,
        })
    }
}

impl TrackedChild {
    fn start(step: &mut Step, child: &str, task: &str, agents: &Agents) -> Result<Self> {
        if let Some(previous) = step.terminal_attempt() {
            let attempt = step
                .attempt()
                .checked_add(1)
                .context("Stage attempt number overflow")?;
            step.remember(previous);
            step.attempt = Some(attempt);
        }
        if step.attempt() > NonZeroU64::MIN {
            step.progress = None;
            step.result = None;
        }
        let nickname = agents.sessions.nickname(child);
        let retry_nickname = nickname
            .is_none()
            .then(|| Instant::now() + Duration::from_secs(1));
        step.assignee = Some(nickname.unwrap_or_else(|| task.to_owned()));
        step.assignee_task = Some(task.to_owned());
        Ok(Self {
            id: child.to_owned(),
            retry_nickname,
            report: ReportCache::new(&agents.reports, child),
        })
    }
}

fn terminal_status(step: &mut Step, status: Status, report: &AgentReport) -> Status {
    let status = if status == Status::Completed {
        report
            .outcome
            .filter(|outcome| outcome.terminal())
            .unwrap_or(status)
    } else {
        status
    };
    if let Some(result) = report.result.as_ref().filter(|text| !text.is_empty()) {
        step.result = Some(result.clone());
    } else if status == Status::Cancelled {
        let progress = report
            .progress
            .as_deref()
            .filter(|text| !text.is_empty())
            .or(step.progress.as_deref().filter(|text| !text.is_empty()));
        step.result = Some(progress.map_or_else(
            || "작업 실행이 중단됐습니다.".to_owned(),
            |progress| format!("작업 실행이 중단됐습니다.\n마지막 진행 보고\n{progress}"),
        ));
    }
    status
}
