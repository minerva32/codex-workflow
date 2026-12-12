use serde::Deserialize;
use std::time::SystemTime;

#[derive(Deserialize)]
pub(super) struct Attribution<'a> {
    turn_id: &'a str,
    turn_trigger: Option<&'a str>,
    parent_turn_id: Option<&'a str>,
    root_turn_id: Option<&'a str>,
}

pub(super) struct Lineage {
    root: String,
    plan_started: SystemTime,
    started: SystemTime,
    pub(super) is_goal: bool,
}

impl Lineage {
    pub(super) fn start(
        id: &str,
        at: SystemTime,
        attribution: Option<&Attribution<'_>>,
        previous: Option<(&str, &Self, bool)>,
    ) -> Self {
        let attribution = attribution.filter(|origin| origin.turn_id == id);
        let root = attribution
            .and_then(|origin| origin.root_turn_id)
            .filter(|root| !root.is_empty())
            .unwrap_or(id);
        let plan_started = previous
            .filter(|(previous_id, lineage, interrupted)| {
                (*interrupted && *previous_id == id)
                    || attribution.is_some_and(|origin| {
                        origin.turn_trigger == Some("goal")
                            && origin.parent_turn_id == Some(previous_id)
                            && origin.root_turn_id == Some(&lineage.root)
                    })
            })
            .map_or(at, |(_, lineage, _)| lineage.plan_started.min(at));
        Self {
            root: root.to_owned(),
            plan_started,
            started: at,
            is_goal: attribution.is_some_and(|origin| origin.turn_trigger == Some("goal")),
        }
    }

    pub(super) fn owns_plan(&self, authored: Option<SystemTime>, modified: SystemTime) -> bool {
        authored.map_or(modified >= self.started, |at| at >= self.plan_started)
    }
}
