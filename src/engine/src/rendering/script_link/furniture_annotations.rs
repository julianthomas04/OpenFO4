//! The furniture's side of the player's clip annotations: which of the annotations the player's
//! animation raised in a piece of furniture its behavior graph takes as graph events.

use crate::rendering::animated_objects::AnimatedObjects;
use crate::sim::{GraphEvent, refr_entity_id};
use crate::utils::{debug_once, info_once};

/// The graph projects (index paths) whose objects take the player's annotations as graph events.
/// A target is one added row.
pub(super) const FORWARD_TARGET_PROJECTS: &[&str] =
    &["animobjects/npcpipboygroundtake01/npcpipboygroundtake01.hkx"];

/// What the filter asks of the objects a candidate's reference names.
pub(super) trait GraphFacts {
    /// The project of the graph the reference's object runs, if it runs one.
    fn graph_project(&self, reference: &str) -> Option<&str>;
    /// Whether that graph has an event of the name.
    fn has_graph_event(&self, reference: &str, name: &str) -> bool;
}

impl GraphFacts for AnimatedObjects {
    fn graph_project(&self, reference: &str) -> Option<&str> {
        AnimatedObjects::graph_project(self, refr_entity_id(reference))
    }

    fn has_graph_event(&self, reference: &str, name: &str) -> bool {
        AnimatedObjects::has_graph_event(self, refr_entity_id(reference), name)
    }
}

/// The candidates whose furniture runs a graph of one of the `targets` that has an event of the
/// candidate's name, in their order. Every other candidate is dropped, and said so once.
pub(super) fn graph_events_for(
    candidates: Vec<GraphEvent>,
    facts: &impl GraphFacts,
    targets: &[&str],
) -> Vec<GraphEvent> {
    candidates
        .into_iter()
        .filter(|candidate| takes(candidate, facts, targets))
        .collect()
}

fn takes(candidate: &GraphEvent, facts: &impl GraphFacts, targets: &[&str]) -> bool {
    let GraphEvent { reference, name } = candidate;
    let Some(project) = facts.graph_project(reference) else {
        debug_once(
            &format!("furniture-annotation-no-graph:{reference}"),
            || {
                format!(
                    "furniture annotation {name:?}: {reference} runs no behavior graph here, \
                 so its annotations are not forwarded"
                )
            },
        );
        return false;
    };
    if !targets.contains(&project) {
        info_once(
            &format!("furniture-annotation-no-target:{reference}"),
            || {
                format!(
                    "furniture annotation {name:?}: the graph {project} of {reference} is no forward \
                 target, so its annotations are not forwarded"
                )
            },
        );
        return false;
    }
    if !facts.has_graph_event(reference, name) {
        debug_once(
            &format!("furniture-annotation-no-event:{reference}:{name}"),
            || {
                format!(
                    "furniture annotation {name:?}: it is no event of its graph {project} on \
                     {reference}, so it is not forwarded"
                )
            },
        );
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const TARGET: &str = "target/project.hkx";
    const OTHER: &str = "other/project.hkx";

    struct Facts {
        projects: Vec<(&'static str, &'static str)>,
        events: Vec<(&'static str, &'static str)>,
    }

    impl GraphFacts for Facts {
        fn graph_project(&self, reference: &str) -> Option<&str> {
            self.projects
                .iter()
                .find(|(key, _)| *key == reference)
                .map(|(_, project)| *project)
        }

        fn has_graph_event(&self, reference: &str, name: &str) -> bool {
            self.events
                .iter()
                .any(|(key, event)| *key == reference && *event == name)
        }
    }

    fn candidate(reference: &str, name: &str) -> GraphEvent {
        GraphEvent {
            reference: reference.to_owned(),
            name: name.to_owned(),
        }
    }

    fn facts() -> Facts {
        Facts {
            projects: vec![("seat", TARGET), ("bench", OTHER)],
            events: vec![("seat", "Go"), ("seat", "Stop"), ("bench", "Go")],
        }
    }

    #[test]
    fn an_event_of_a_target_graph_passes_in_the_order_of_the_candidates() {
        let candidates = vec![candidate("seat", "Stop"), candidate("seat", "Go")];

        let taken = graph_events_for(candidates.clone(), &facts(), &[TARGET]);

        assert_eq!(taken, candidates);
    }

    #[test]
    fn a_name_the_graph_has_no_event_of_is_dropped() {
        let taken = graph_events_for(vec![candidate("seat", "Nope")], &facts(), &[TARGET]);

        assert_eq!(taken, []);
    }

    #[test]
    fn a_graph_of_a_project_that_is_no_target_takes_nothing() {
        let taken = graph_events_for(vec![candidate("bench", "Go")], &facts(), &[TARGET]);

        assert_eq!(taken, []);
    }

    #[test]
    fn a_reference_without_a_graph_takes_nothing() {
        let taken = graph_events_for(vec![candidate("gone", "Go")], &facts(), &[TARGET]);

        assert_eq!(taken, []);
    }

    #[test]
    fn without_targets_nothing_passes() {
        let taken = graph_events_for(vec![candidate("seat", "Go")], &facts(), &[]);

        assert_eq!(taken, []);
    }

    #[test]
    fn the_target_table_is_the_pickup_project_only() {
        assert_eq!(
            FORWARD_TARGET_PROJECTS,
            ["animobjects/npcpipboygroundtake01/npcpipboygroundtake01.hkx"]
        );
    }
}
