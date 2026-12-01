use std::collections::HashMap;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};

use crate::agents::{ActivityRecord, Agents};
use crate::model::Plan;
use crate::store::Store;
use crate::transcript::{EventKind, PayloadKind, Sessions, Transcript};
use crate::write_stdout;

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

    pub(crate) fn run(mut self, plan: &mut Plan, store: &Store<'_>) -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(900);
        while Instant::now() < deadline {
            let Some(event) = self.transcript.next()? else {
                if self.agents.refresh_reports(plan)? {
                    store.publish(plan)?;
                }
                thread::sleep(Duration::from_millis(150));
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
                plan.settle_joins();
                store.publish(plan)?;
                write_stdout(&event)?;
                if self.agents.settled(plan) {
                    return Ok(());
                }
            }
        }
        self.agents.block_unresolved(plan);
        plan.settle_joins();
        store.publish(plan)?;
        bail!(
            "The turn ended or monitoring expired before all tracked agents reported a terminal event."
        )
    }
}
