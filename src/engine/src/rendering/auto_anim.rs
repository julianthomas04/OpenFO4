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

pub(super) struct AutoAnim {
    refs: Vec<String>,
    elapsed: f32,
    /// Refs already reported as not resident, so the retry every interval
    /// stays quiet until the object streams in.
    reported_absent: HashSet<String>,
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
            reported_absent: HashSet::new(),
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
                Err(ActivationError::NotResident(_)) => {
                    if self.reported_absent.insert(key.clone()) {
                        info!(
                            "{ENV_VAR}: {key} is not resident; retrying every {TOGGLE_INTERVAL_SECONDS}s"
                        );
                    }
                }
                Err(error) => warn!("{ENV_VAR}: {error}"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::hook_world::{READY, SPAWNED_BEFORE_THE_REVEAL};
    use super::*;

    fn auto_anim() -> AutoAnim {
        AutoAnim {
            refs: vec!["0A0001:Test.esm".to_owned()],
            elapsed: 0.0,
            reported_absent: HashSet::new(),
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
        let tried_before = auto_anim.reported_absent.len();
        auto_anim.tick(TOGGLE_INTERVAL_SECONDS, || READY, &mut objects);

        assert_eq!(tried_before, 0);
        assert_eq!(auto_anim.reported_absent.len(), 1);
    }
}
