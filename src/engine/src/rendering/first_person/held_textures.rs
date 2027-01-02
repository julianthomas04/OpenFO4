//! Keeps a model on the first-person body out of sight until its textures are ready, so it is never
//! seen in stand-in textures.

use std::time::Instant;

use crate::rendering::broken_asset::BrokenAsset;
use crate::rendering::gpu_driven::TextureHandle;
use crate::rendering::texture_streaming::readiness::{
    FirstShow, FirstShowGate, TextureReadiness, unready_textures,
};
use crate::rendering::texture_streaming::residency::TextureResidency;
use crate::rendering::texture_streaming::view_binding::ViewBinding;

#[derive(Debug, Default)]
pub struct HeldTextures {
    first_show: FirstShowGate,
    overdue_reported: bool,
}

impl HeldTextures {
    /// Whether the model whose textures are `handles` may be drawn at `now`. Textures that are not
    /// ready after `TEXTURE_READY_DEADLINE` are reported to `residency` once, as the broken asset
    /// `overdue` builds.
    pub fn may_draw(
        &mut self,
        handles: &[TextureHandle],
        residency: &mut TextureResidency,
        binding: &ViewBinding,
        now: Instant,
        overdue: impl FnOnce(std::time::Duration, Vec<String>) -> BrokenAsset,
    ) -> bool {
        let readiness = handles
            .iter()
            .map(|&handle| TextureReadiness::of_binding(residency, binding, handle));
        match self.first_show.admission(readiness, now) {
            FirstShow::Admit => true,
            FirstShow::Wait => false,
            FirstShow::Overdue if self.overdue_reported => false,
            FirstShow::Overdue => {
                self.overdue_reported = true;
                let waiting = unready_textures(residency, binding, handles.iter().copied());
                residency.report_broken(overdue(self.first_show.waited(), waiting));
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::rendering::first_person::weapon::weapon_textures_overdue;
    use crate::rendering::gpu_driven::MAX_TEXTURES;
    use crate::rendering::texture_streaming::ResidencyPolicy;
    use crate::rendering::texture_streaming::readiness::{MAX_WAIT_STEP, TEXTURE_READY_DEADLINE};

    const LAST_STEP_BEFORE_DEADLINE: Duration =
        TEXTURE_READY_DEADLINE.saturating_sub(MAX_WAIT_STEP);

    const RIFLE_STOCK: TextureHandle = TextureHandle {
        slot: 4,
        generation: 1,
    };
    const RIFLE_BARREL: TextureHandle = TextureHandle {
        slot: 5,
        generation: 1,
    };

    struct Rig {
        residency: TextureResidency,
        binding: ViewBinding,
        held: HeldTextures,
        now: Instant,
    }

    impl Rig {
        fn new() -> Self {
            let mut residency = TextureResidency::new(
                ResidencyPolicy {
                    global_skip: 0,
                    max_anisotropy: 16,
                },
                "no-such-asset-root",
            );
            residency.track_pending_for_test(RIFLE_STOCK);
            residency.track_pending_for_test(RIFLE_BARREL);
            let mut rig = Self {
                residency,
                binding: ViewBinding::new(MAX_TEXTURES as usize),
                held: HeldTextures::default(),
                now: Instant::now(),
            };
            assert!(!rig.may_draw(), "the first frame starts the wait");
            rig
        }

        fn may_draw(&mut self) -> bool {
            self.held.may_draw(
                &[RIFLE_STOCK, RIFLE_BARREL],
                &mut self.residency,
                &self.binding,
                self.now,
                weapon_textures_overdue,
            )
        }

        fn load_and_bind(&mut self, handle: TextureHandle) {
            self.residency.track_missing_for_test(handle);
            self.binding.note_change(handle.slot);
            self.binding.mark_bound();
        }

        fn wait_for(&mut self, duration: Duration) {
            let mut waited = Duration::ZERO;
            while waited < duration {
                self.now += MAX_WAIT_STEP;
                waited += MAX_WAIT_STEP;
                assert!(!self.may_draw());
            }
        }
    }

    #[test]
    fn a_weapon_stays_out_of_sight_until_every_texture_is_loaded_and_bound() {
        let mut rig = Rig::new();
        assert!(!rig.may_draw(), "nothing is loaded");

        rig.load_and_bind(RIFLE_STOCK);
        assert!(!rig.may_draw(), "the barrel is still loading");

        rig.residency.track_missing_for_test(RIFLE_BARREL);
        rig.binding.note_change(RIFLE_BARREL.slot);
        assert!(
            !rig.may_draw(),
            "the barrel is loaded but the bind group still samples its stand-in"
        );

        rig.binding.mark_bound();
        assert!(rig.may_draw());
    }

    #[test]
    fn a_weapon_without_textures_may_be_drawn_at_once() {
        let mut rig = Rig::new();
        assert!(rig.held.may_draw(
            &[],
            &mut rig.residency,
            &rig.binding,
            rig.now,
            weapon_textures_overdue
        ));
    }

    #[test]
    fn a_weapon_that_was_drawn_stays_drawn_while_a_texture_loads_again() {
        let mut rig = Rig::new();
        rig.load_and_bind(RIFLE_STOCK);
        rig.load_and_bind(RIFLE_BARREL);
        assert!(rig.may_draw());

        rig.residency.track_pending_for_test(RIFLE_STOCK);

        assert!(rig.may_draw());
    }

    #[test]
    fn a_weapon_ready_in_time_reports_nothing() {
        let mut rig = Rig::new();
        rig.wait_for(LAST_STEP_BEFORE_DEADLINE);
        rig.load_and_bind(RIFLE_STOCK);
        rig.load_and_bind(RIFLE_BARREL);

        rig.now += MAX_WAIT_STEP;
        assert!(rig.may_draw());

        assert_eq!(rig.residency.take_broken(), Vec::new());
    }

    #[test]
    fn a_weapon_not_ready_before_the_deadline_reports_nothing_yet() {
        let mut rig = Rig::new();
        rig.wait_for(LAST_STEP_BEFORE_DEADLINE);

        assert_eq!(rig.residency.take_broken(), Vec::new());
    }

    #[test]
    fn an_overdue_weapon_is_reported_once_however_long_it_keeps_waiting() {
        let mut rig = Rig::new();

        rig.wait_for(TEXTURE_READY_DEADLINE + MAX_WAIT_STEP * 4);

        assert_eq!(rig.residency.take_broken().len(), 1);
    }

    #[test]
    fn a_weapon_not_ready_at_the_deadline_is_reported_with_the_textures_it_waits_for() {
        let mut rig = Rig::new();
        rig.load_and_bind(RIFLE_STOCK);

        rig.wait_for(TEXTURE_READY_DEADLINE);

        let broken = rig.residency.take_broken();
        assert_eq!(
            broken,
            vec![BrokenAsset::HeldWeaponTexturesOverdue {
                waited: TEXTURE_READY_DEADLINE,
                waiting: vec!["'textures/test.dds' (waiting for its read to start)".to_owned()],
            }]
        );
        assert_eq!(
            broken[0].to_string(),
            "the textures of the weapon in hand are not ready after 30.0s: \
             'textures/test.dds' (waiting for its read to start)"
        );
    }
}
