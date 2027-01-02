//! Dev hook (`OPENFO4_AUTO_ANIM="ref1,ref2,..."`): once the player has spawned,
//! toggle every listed REFR's animation at a fixed interval. Exercises the
//! open/close path where OS input cannot be injected into the window.

use std::collections::HashSet;

use tracing::{info, warn};

use super::animated_objects::{ActivationError, AnimatedObjects};
use super::hook_world::HookWorld;
use crate::sim::refr_entity_id;

const ENV_VAR: &str = "OPENFO4_AUTO_ANIM";
const TOGGLE_INTERVAL_SECONDS: f32 = 3.0;

/// A refusal of the toggle that the hook retries at every interval.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum RetriedRefusal {
    NotResident,
    OwnedByGraph,
}

pub(super) struct AutoAnim {
    refs: Vec<String>,
    elapsed: f32,
    /// Each ref with each kind of refusal already reported for it, so the retry every interval
    /// stays quiet and a ref whose refusal changes is reported again.
    reported_refusals: HashSet<(String, RetriedRefusal)>,
}

impl AutoAnim {
    pub fn from_env() -> Self {
        let refs = crate::utils::optional_env_var(ENV_VAR).map_or_default(|list| {
            list.split(',')
                .map(|key| key.trim().to_owned())
                .filter(|key| !key.is_empty())
                .collect()
        });
        Self {
            refs,
            elapsed: 0.0,
            reported_refusals: HashSet::new(),
        }
    }

    #[cfg(test)]
    pub fn toggling(refs: &[&str]) -> Self {
        Self {
            refs: refs.iter().map(|key| (*key).to_owned()).collect(),
            elapsed: 0.0,
            reported_refusals: HashSet::new(),
        }
    }

    /// `world` reports the world the hook acts on; it is only consulted when refs are
    /// configured.
    pub fn tick(
        &mut self,
        dt: f32,
        world: impl FnOnce() -> HookWorld,
        objects: &mut AnimatedObjects,
    ) {
        if self.refs.is_empty() || !world().is_ready() {
            return;
        }
        self.elapsed += dt;
        if self.elapsed < TOGGLE_INTERVAL_SECONDS {
            return;
        }
        self.elapsed = 0.0;
        for key in &self.refs {
            match objects.toggle(refr_entity_id(key), None) {
                Ok(()) => info!("{ENV_VAR}: toggled {key}"),
                Err(error @ ActivationError::NotResident(_)) => report_once(
                    &mut self.reported_refusals,
                    key,
                    RetriedRefusal::NotResident,
                    &error,
                ),
                Err(error @ ActivationError::OwnedByGraph { .. }) => report_once(
                    &mut self.reported_refusals,
                    key,
                    RetriedRefusal::OwnedByGraph,
                    &error,
                ),
                Err(error) => warn!("{ENV_VAR}: {error}"),
            }
        }
    }
}

/// Logs the refusal `error` of `key` unless its kind is already reported for that ref.
fn report_once(
    reported: &mut HashSet<(String, RetriedRefusal)>,
    key: &str,
    kind: RetriedRefusal,
    error: &ActivationError,
) {
    if reported.insert((key.to_owned(), kind)) {
        info!("{ENV_VAR}: {key}: {error}; retrying every {TOGGLE_INTERVAL_SECONDS}s");
    }
}

#[cfg(test)]
mod tests {
    use super::super::hook_world::{READY, SPAWNED_BEFORE_THE_REVEAL};
    use super::*;
    use crate::anim::object_graph::ObjectGraphs;
    use crate::anim::object_graph::test_support::{POD_PROJECT, write_pod_unit};
    use crate::audio::test_support::SharedBuffer;
    use crate::rendering::animated_objects::ActivatorKind;
    use crate::rendering::animated_objects::tests::graphs::placed_pod_as;

    #[test]
    fn a_ref_whose_graph_owns_its_animation_is_reported_once_and_not_at_every_interval() {
        const KEY: &str = "0330C3:Fallout4.esm";
        let root = tempfile::tempdir().unwrap();
        write_pod_unit(root.path());
        let mut objects =
            AnimatedObjects::with_graphs(ObjectGraphs::new(root.path().to_str().unwrap()));
        objects.apply_events(vec![placed_pod_as(
            KEY,
            Some(POD_PROJECT.to_owned()),
            ActivatorKind::Other,
        )]);
        let mut auto_anim = AutoAnim {
            refs: vec![KEY.to_owned()],
            elapsed: 0.0,
            reported_refusals: HashSet::new(),
        };
        let log = SharedBuffer::default();
        let guard = log.capture("info");

        for _ in 0..3 {
            auto_anim.tick(TOGGLE_INTERVAL_SECONDS, || READY, &mut objects);
        }

        drop(guard);
        let log = log.drain();
        let lines: Vec<&str> = log.lines().collect();
        assert_eq!(lines.len(), 1, "{log}");
        assert!(lines[0].trim_start().starts_with("INFO"), "{log}");
        assert!(
            lines[0].contains(KEY) && lines[0].contains(POD_PROJECT),
            "{log}"
        );
    }

    #[test]
    fn every_ref_whose_graph_owns_its_animation_is_reported_once_for_itself() {
        const KEYS: [&str; 2] = ["0330C5:Fallout4.esm", "0330C6:Fallout4.esm"];
        let root = tempfile::tempdir().unwrap();
        write_pod_unit(root.path());
        let mut objects =
            AnimatedObjects::with_graphs(ObjectGraphs::new(root.path().to_str().unwrap()));
        for key in KEYS {
            objects.apply_events(vec![placed_pod_as(
                key,
                Some(POD_PROJECT.to_owned()),
                ActivatorKind::Other,
            )]);
        }
        let mut auto_anim = AutoAnim::toggling(&KEYS);
        let log = SharedBuffer::default();
        let guard = log.capture("info");

        for _ in 0..3 {
            auto_anim.tick(TOGGLE_INTERVAL_SECONDS, || READY, &mut objects);
        }

        drop(guard);
        let log = log.drain();
        assert_eq!(log.lines().count(), KEYS.len(), "{log}");
        for key in KEYS {
            let reports = log.lines().filter(|line| line.contains(key)).count();
            assert_eq!(reports, 1, "{key}: {log}");
        }
    }

    #[test]
    fn a_ref_reported_absent_is_reported_again_when_its_graph_refuses_once_it_streams_in() {
        const KEY: &str = "0330C4:Fallout4.esm";
        let root = tempfile::tempdir().unwrap();
        write_pod_unit(root.path());
        let mut objects =
            AnimatedObjects::with_graphs(ObjectGraphs::new(root.path().to_str().unwrap()));
        let mut auto_anim = AutoAnim {
            refs: vec![KEY.to_owned()],
            elapsed: 0.0,
            reported_refusals: HashSet::new(),
        };
        let log = SharedBuffer::default();
        let guard = log.capture("info");

        auto_anim.tick(TOGGLE_INTERVAL_SECONDS, || READY, &mut objects);
        objects.apply_events(vec![placed_pod_as(
            KEY,
            Some(POD_PROJECT.to_owned()),
            ActivatorKind::Other,
        )]);
        auto_anim.tick(TOGGLE_INTERVAL_SECONDS, || READY, &mut objects);

        drop(guard);
        let log = log.drain();
        assert!(
            log.lines()
                .any(|line| line.contains(KEY) && line.contains(POD_PROJECT)),
            "the graph's refusal after the absence is not reported: {log}"
        );
    }

    fn auto_anim() -> AutoAnim {
        AutoAnim {
            refs: vec!["0A0001:Test.esm".to_owned()],
            elapsed: 0.0,
            reported_refusals: HashSet::new(),
        }
    }

    #[test]
    fn nothing_is_toggled_before_the_reveal_and_the_objects_are_tried_after_it() {
        let mut auto_anim = auto_anim();
        let mut objects = AnimatedObjects::default();

        auto_anim.tick(
            TOGGLE_INTERVAL_SECONDS,
            || SPAWNED_BEFORE_THE_REVEAL,
            &mut objects,
        );
        let tried_before = auto_anim.reported_refusals.len();
        auto_anim.tick(TOGGLE_INTERVAL_SECONDS, || READY, &mut objects);

        assert_eq!(tried_before, 0);
        assert_eq!(auto_anim.reported_refusals.len(), 1);
    }
}
