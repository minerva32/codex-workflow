use std::collections::HashMap;
use std::num::NonZeroU64;

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Status {
    Pending,
    InProgress,
    Verifying,
    Completed,
    Failed,
    Blocked,
    Cancelled,
}

impl Status {
    pub(crate) const fn active(self) -> bool {
        matches!(self, Self::InProgress | Self::Verifying)
    }

    pub(crate) const fn terminal(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Failed | Self::Blocked | Self::Cancelled
        )
    }

    pub(crate) const fn class(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::InProgress => "in_progress",
            Self::Verifying => "verifying",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Blocked => "blocked",
            Self::Cancelled => "cancelled",
        }
    }

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Pending => "대기",
            Self::InProgress => "진행 중",
            Self::Verifying => "검증 중",
            Self::Completed => "완료",
            Self::Failed => "실패",
            Self::Blocked => "막힘",
            Self::Cancelled => "중단",
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Plan {
    pub(crate) title: String,
    pub(crate) steps: Vec<Step>,
    #[serde(flatten)]
    extra: Map<String, Value>,
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Step {
    pub(crate) name: String,
    pub(crate) status: Status,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) after: Option<Vec<usize>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) agent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) retry_agents: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) agent_join: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) attempt: Option<NonZeroU64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) assignee: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) assignee_task: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) progress: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) result: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) history: Option<Vec<Attempt>>,
    #[serde(flatten)]
    extra: Map<String, Value>,
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Attempt {
    attempt: NonZeroU64,
    state: String,
    assignee: String,
    assignee_task: String,
    summary: String,
}

impl Step {
    pub(crate) fn after(&self) -> &[usize] {
        self.after.as_deref().unwrap_or_default()
    }

    pub(crate) fn attempt(&self) -> NonZeroU64 {
        self.attempt.unwrap_or(NonZeroU64::MIN)
    }

    pub(crate) fn remember(&mut self, previous: Attempt) {
        let history = self.history.get_or_insert_with(Vec::new);
        if !history
            .iter()
            .any(|entry| entry.attempt == previous.attempt)
        {
            history.push(previous);
        }
    }

    pub(crate) fn terminal_attempt(&self) -> Option<Attempt> {
        self.status.terminal().then(|| Attempt {
            attempt: self.attempt(),
            state: self.status.label().to_owned(),
            assignee: self.assignee.clone().unwrap_or_default(),
            assignee_task: self.assignee_task.clone().unwrap_or_default(),
            summary: self
                .result
                .as_ref()
                .filter(|text| !text.is_empty())
                .or(self.progress.as_ref().filter(|text| !text.is_empty()))
                .or(self.detail.as_ref())
                .cloned()
                .unwrap_or_default(),
        })
    }
}

impl Plan {
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            !self.steps.is_empty(),
            "Provide at least one workflow stage."
        );
        for (index, step) in self.steps.iter().enumerate() {
            let number = index + 1;
            ensure!(
                step.after()
                    .iter()
                    .all(|&after| (1..number).contains(&after)),
                "Stage {number} must reference earlier prerequisites."
            );
        }
        Ok(())
    }

    pub(crate) fn worker_paths(&self) -> Result<HashMap<String, usize>> {
        let mut workers = HashMap::new();
        for (index, step) in self.steps.iter().enumerate() {
            if let Some(agent) = &step.agent {
                ensure!(
                    step.status == Status::Pending,
                    "Tracked steps must start pending."
                );
                for name in std::iter::once(agent).chain(step.retry_agents.iter().flatten()) {
                    ensure!(
                        !name.is_empty()
                            && name.bytes().all(|character| character.is_ascii_lowercase()
                                || character.is_ascii_digit()
                                || character == b'_')
                            && workers.insert(format!("/root/{name}"), index).is_none(),
                        "Tracked agents must have unique task names."
                    );
                }
            }
            if step.agent_join == Some(true) {
                ensure!(
                    step.agent.is_none()
                        && !step.after().is_empty()
                        && step.status == Status::Pending,
                    "An agent join must start pending with prerequisites."
                );
            }
        }
        ensure!(
            !workers.is_empty(),
            "Provide at least one tracked agent task name."
        );
        Ok(workers)
    }

    pub(crate) fn restore_history(&mut self, previous: Self, initialize_history: bool) {
        if previous.title != self.title {
            return;
        }
        for (step, mut old) in self.steps.iter_mut().zip(previous.steps) {
            if step.name != old.name || step.attempt() < old.attempt() {
                continue;
            }
            step.history = old
                .history
                .take()
                .or_else(|| initialize_history.then(Vec::new));
            if step.attempt() > old.attempt() {
                if let Some(previous) = old.terminal_attempt() {
                    step.remember(previous);
                }
            } else if step.status != Status::Pending {
                step.assignee = step.assignee.take().or(old.assignee);
                step.assignee_task = step.assignee_task.take().or(old.assignee_task);
            }
        }
    }

    pub(crate) fn check_live_revision(&self, previous: &Self) -> Result<()> {
        let tracked = |plan: &Self| {
            plan.steps
                .iter()
                .enumerate()
                .filter(|(_, step)| step.agent.is_some())
                .map(|(index, step)| {
                    (
                        index,
                        step.name.clone(),
                        step.agent.clone(),
                        step.retry_agents.clone(),
                    )
                })
                .collect::<Vec<_>>()
        };
        ensure!(
            self.title == previous.title && tracked(self) == tracked(previous),
            "Keep the title and tracked stages in place while their agent watcher is running."
        );
        Ok(())
    }

    pub(crate) fn keep_tracked_state(&mut self, previous: &Self) {
        for (step, old) in self.steps.iter_mut().zip(&previous.steps) {
            if old.agent.is_some() {
                step.status = old.status;
                step.attempt = old.attempt;
                step.assignee.clone_from(&old.assignee);
                step.assignee_task.clone_from(&old.assignee_task);
                step.progress.clone_from(&old.progress);
                step.result.clone_from(&old.result);
            }
        }
    }

    pub(crate) fn settle_joins(&mut self) {
        for index in 0..self.steps.len() {
            let join = &self.steps[index];
            if join.agent_join != Some(true) {
                continue;
            }
            let statuses = || join.after().iter().map(|&n| self.steps[n - 1].status);
            self.steps[index].status = if statuses().all(|status| status == Status::Completed) {
                Status::Completed
            } else if statuses().all(Status::terminal) {
                Status::Blocked
            } else {
                Status::Pending
            };
        }
    }
}
