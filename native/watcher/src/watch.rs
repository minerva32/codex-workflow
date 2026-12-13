use std::collections::HashMap;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};

use crate::agents::{ActivityRecord, Agents};
use crate::model::Plan;
use crate::store::Store;
use crate::transcript::{Event, EventKind, PayloadKind, Sessions, Transcript};
use crate::write_stdout;

const POLL_INTERVAL: Duration = Duration::from_millis(150);
const RETRY_GRACE: Duration = Duration::from_secs(90);

pub(crate) struct Watch {
    agents: Agents,
    transcript: Transcript,
    turn: String,
}

impl Watch {
    pub(crate) fn start(
        workers: HashMap<String, usize>,
        sessions: Sessions,
        reports: PathBuf,
    ) -> Result<Self> {
        let mut transcript = Transcript::open(&sessions.transcript)?;
        let turn = transcript.arm()?;
        Ok(Self {
            agents: Agents::new(workers, sessions, reports),
            transcript,
            turn,
        })
    }

    pub(crate) fn run(mut self, plan: &mut Plan, store: &mut Store<'_>) -> Result<()> {
        let outcome = self.follow(plan, store);
        if outcome.is_err() {
            self.agents.block_unresolved(plan);
            plan.settle_joins();
            store.publish(plan)?;
        }
        outcome
    }

    fn follow(&mut self, plan: &mut Plan, store: &mut Store<'_>) -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(900);
        let mut retry_deadline = None;
        while Instant::now() < deadline {
            if store.has_revision() {
                let _lock = store.revision_lock()?;
                store.apply_revision(plan)?;
            }
            let Some(record) = self.transcript.next_record()? else {
                if self.agents.refresh_reports(plan)? {
                    plan.settle_joins();
                    store.publish(plan)?;
                }
                // Only decide to stop after consuming all complete records already on disk.
                let wait = if self.agents.settled(plan) {
                    if !self.agents.awaiting_retry(plan) {
                        return Ok(());
                    }
                    let until = *retry_deadline.get_or_insert_with(|| Instant::now() + RETRY_GRACE);
                    let remaining = until.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Ok(());
                    }
                    POLL_INTERVAL.min(remaining)
                } else {
                    POLL_INTERVAL
                };
                thread::sleep(wait);
                continue;
            };
            let Some(event) = Event::parse(record) else {
                continue;
            };
            let Some(payload) = event.payload else {
                continue;
            };
            if event.kind != Some(EventKind::EventMsg)
                || payload.turn_id.as_deref() != Some(&self.turn)
            {
                continue;
            }
            if payload.kind.as_ref().is_some_and(PayloadKind::ends_turn) {
                if self.agents.refresh_reports(plan)? {
                    plan.settle_joins();
                    store.publish(plan)?;
                }
                if self.agents.settled(plan) {
                    return Ok(());
                }
                break;
            }
            let Some(item) = payload
                .item
                .filter(|_| payload.kind == Some(PayloadKind::ItemCompleted))
            else {
                continue;
            };
            let record = ActivityRecord {
                item,
                timestamp: event.timestamp,
            };
            if let Some(event) = self.agents.apply(record, plan)? {
                retry_deadline = None;
                plan.settle_joins();
                store.publish(plan)?;
                write_stdout(&event)?;
            }
        }
        if self.agents.settled(plan) {
            return Ok(());
        }
        bail!(
            "The turn ended or monitoring expired before all tracked agents reported a terminal event."
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserved_retry_grace_is_ninety_seconds() {
        assert_eq!(RETRY_GRACE, Duration::from_secs(90));
    }
}
