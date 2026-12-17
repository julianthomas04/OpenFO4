//! Whether a mesh using a texture would draw it as it is meant to look: loaded (or settled on
//! its stand-in because its file is missing) and sampled by the material bind group.

use std::time::{Duration, Instant};

use crate::rendering::gpu_driven::{TextureArray, TextureHandle};
use crate::rendering::texture_streaming::residency::{TextureLoad, TextureResidency};
use crate::rendering::texture_streaming::view_binding::ViewBinding;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextureReadiness {
    /// Its file is still being read, or it was found broken and the game is ending.
    Loading,
    /// Loaded, or settled on its stand-in because its file is missing, but the material bind
    /// group still samples the view the slot held before.
    Unbound,
    Ready,
}

impl TextureReadiness {
    pub fn of(load: Option<TextureLoad>, view_bound: bool) -> Self {
        match load {
            Some(TextureLoad::Resident | TextureLoad::Missing) if view_bound => Self::Ready,
            Some(TextureLoad::Resident | TextureLoad::Missing) => Self::Unbound,
            Some(TextureLoad::Pending | TextureLoad::Broken) | None => Self::Loading,
        }
    }

    pub fn of_handle(
        residency: &TextureResidency,
        array: &TextureArray,
        handle: TextureHandle,
    ) -> Self {
        Self::of_binding(residency, array.view_binding(), handle)
    }

    pub fn of_binding(
        residency: &TextureResidency,
        binding: &ViewBinding,
        handle: TextureHandle,
    ) -> Self {
        Self::of(residency.load_of(handle), binding.is_bound(handle.slot))
    }
}

/// How long a model may wait for its textures before the load counts as hung.
pub const TEXTURE_READY_DEADLINE: Duration = Duration::from_secs(30);

/// The longest step one update adds to a wait, so a stall of the whole process
/// (a debugger, a suspended window) is not taken for a hung texture.
pub const MAX_WAIT_STEP: Duration = Duration::from_millis(250);

/// What to do with a model or a staged cell whose textures are being waited for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Every texture is ready.
    Promote,
    /// Some texture is not ready yet. `only_unbound`: every one that is not is merely waiting
    /// for the next bind group rebuild.
    Wait { only_unbound: bool },
    /// Some texture is still not ready after `TEXTURE_READY_DEADLINE`.
    Overdue,
}

pub fn verdict(textures: impl IntoIterator<Item = TextureReadiness>, waited: Duration) -> Verdict {
    let mut ready = true;
    let mut only_unbound = true;
    for texture in textures {
        match texture {
            TextureReadiness::Ready => {}
            TextureReadiness::Unbound => ready = false,
            TextureReadiness::Loading => {
                ready = false;
                only_unbound = false;
                break;
            }
        }
    }
    if ready {
        Verdict::Promote
    } else if waited >= TEXTURE_READY_DEADLINE {
        Verdict::Overdue
    } else {
        Verdict::Wait { only_unbound }
    }
}

/// Measures a wait in steps of one update each, so a stall of the whole process is not counted
/// in full.
#[derive(Debug, Default)]
pub struct WaitClock {
    last_update: Option<Instant>,
}

impl WaitClock {
    /// The time since the previous update, at most `MAX_WAIT_STEP`; none for the first update
    /// and the first one after a suspension.
    pub fn step(&mut self, now: Instant) -> Duration {
        let step = self
            .last_update
            .map_or(Duration::ZERO, |last| now.saturating_duration_since(last))
            .min(MAX_WAIT_STEP);
        self.last_update = Some(now);
        step
    }

    /// Forgets the previous update, for frames on which the wait is not looked at.
    pub fn suspend(&mut self) {
        self.last_update = None;
    }
}

/// What the gate says about drawing the model this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FirstShow {
    Admit,
    Wait,
    /// Some texture is still not ready after `TEXTURE_READY_DEADLINE`; the load counts as hung.
    Overdue,
}

/// Lets a model that is loaded before it is shown take its first frame only once every texture
/// it uses is ready, so a stand-in is never on screen. Once open it stays open: a texture that
/// later refines (a finer mip is bound) is no reason to take a model that is in sight out again.
/// A model whose textures are not ready after `TEXTURE_READY_DEADLINE` is overdue instead of
/// staying out of sight for good.
#[derive(Debug, Default)]
pub struct FirstShowGate {
    open: bool,
    waited: Duration,
    clock: WaitClock,
}

impl FirstShowGate {
    /// Whether the model may be drawn at `now`, given the readiness of all its textures.
    pub fn admission(
        &mut self,
        textures: impl IntoIterator<Item = TextureReadiness>,
        now: Instant,
    ) -> FirstShow {
        if self.open {
            return FirstShow::Admit;
        }
        self.waited += self.clock.step(now);
        match verdict(textures, self.waited) {
            Verdict::Promote => {
                self.open = true;
                FirstShow::Admit
            }
            Verdict::Wait { .. } => FirstShow::Wait,
            Verdict::Overdue => FirstShow::Overdue,
        }
    }

    /// How long the model has waited for its textures.
    pub fn waited(&self) -> Duration {
        self.waited
    }
}

/// The textures of `handles` that are not ready, each described with how far its load has got.
pub fn unready_textures(
    residency: &TextureResidency,
    binding: &ViewBinding,
    handles: impl IntoIterator<Item = TextureHandle>,
) -> Vec<String> {
    handles
        .into_iter()
        .filter_map(
            |handle| match TextureReadiness::of_binding(residency, binding, handle) {
                TextureReadiness::Ready => None,
                TextureReadiness::Unbound => Some(format!(
                    "{} (loaded, not yet in the material bind group)",
                    residency.describe(handle)
                )),
                TextureReadiness::Loading => Some(residency.describe(handle)),
            },
        )
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use TextureReadiness::{Loading, Ready, Unbound};

    #[test]
    fn a_texture_is_ready_once_loaded_or_settled_on_its_stand_in_and_bound() {
        for load in [TextureLoad::Resident, TextureLoad::Missing] {
            assert_eq!(TextureReadiness::of(Some(load), true), Ready);
            assert_eq!(TextureReadiness::of(Some(load), false), Unbound);
        }
    }

    #[test]
    fn a_pending_broken_or_untracked_texture_is_still_loading() {
        for load in [Some(TextureLoad::Pending), Some(TextureLoad::Broken), None] {
            assert_eq!(TextureReadiness::of(load, true), Loading);
        }
    }

    #[test]
    fn a_model_without_textures_is_promoted_at_once() {
        assert_eq!(verdict([], Duration::ZERO), Verdict::Promote);
    }

    #[test]
    fn a_model_is_promoted_only_when_every_texture_is_ready() {
        assert_eq!(verdict([Ready, Ready], Duration::ZERO), Verdict::Promote);
        assert_eq!(
            verdict([Ready, Loading], Duration::ZERO),
            Verdict::Wait {
                only_unbound: false
            }
        );
    }

    #[test]
    fn a_model_waiting_only_for_the_bind_group_says_so() {
        assert_eq!(
            verdict([Ready, Unbound], Duration::ZERO),
            Verdict::Wait { only_unbound: true }
        );
        assert_eq!(
            verdict([Unbound, Loading], Duration::ZERO),
            Verdict::Wait {
                only_unbound: false
            }
        );
    }

    #[test]
    fn the_verdict_stops_reading_at_the_first_loading_texture() {
        let textures = [Ready, Loading]
            .into_iter()
            .chain(std::iter::from_fn(|| panic!("read past a loading texture")));
        assert_eq!(
            verdict(textures, Duration::ZERO),
            Verdict::Wait {
                only_unbound: false
            }
        );
    }

    #[test]
    fn a_model_still_waiting_at_the_deadline_is_overdue() {
        let just_before = TEXTURE_READY_DEADLINE.saturating_sub(Duration::from_millis(1));
        assert_eq!(
            verdict([Loading], just_before),
            Verdict::Wait {
                only_unbound: false
            }
        );
        assert_eq!(verdict([Loading], TEXTURE_READY_DEADLINE), Verdict::Overdue);
        assert_eq!(
            verdict([Ready], TEXTURE_READY_DEADLINE),
            Verdict::Promote,
            "a model that became ready in time is not overdue"
        );
    }

    fn after(start: Instant, step: Duration) -> Instant {
        start + step
    }

    #[test]
    fn a_gate_stays_shut_until_every_texture_is_ready() {
        let mut gate = FirstShowGate::default();
        let now = Instant::now();
        assert_eq!(gate.admission([Ready, Unbound], now), FirstShow::Wait);
        assert_eq!(gate.admission([Ready, Loading], now), FirstShow::Wait);
        assert_eq!(gate.admission([Ready, Ready], now), FirstShow::Admit);
    }

    #[test]
    fn a_gate_admits_a_model_without_textures() {
        assert_eq!(
            FirstShowGate::default().admission([], Instant::now()),
            FirstShow::Admit
        );
    }

    #[test]
    fn an_open_gate_stays_open_while_a_texture_refines() {
        let mut gate = FirstShowGate::default();
        let now = Instant::now();
        assert_eq!(gate.admission([Ready], now), FirstShow::Admit);
        assert_eq!(gate.admission([Unbound, Loading], now), FirstShow::Admit);
    }

    #[test]
    fn a_gate_that_keeps_waiting_becomes_overdue_at_the_deadline() {
        let mut gate = FirstShowGate::default();
        let mut now = Instant::now();
        gate.admission([Loading], now);
        while gate.waited() + MAX_WAIT_STEP < TEXTURE_READY_DEADLINE {
            now = after(now, MAX_WAIT_STEP);
            assert_eq!(gate.admission([Loading], now), FirstShow::Wait);
        }
        now = after(now, MAX_WAIT_STEP);
        assert_eq!(gate.admission([Loading], now), FirstShow::Overdue);
        assert_eq!(gate.waited(), TEXTURE_READY_DEADLINE);
    }

    #[test]
    fn a_model_whose_last_texture_gets_ready_at_the_deadline_is_admitted() {
        let mut gate = FirstShowGate::default();
        let mut now = Instant::now();
        gate.admission([Loading], now);
        while gate.waited() < TEXTURE_READY_DEADLINE {
            now = after(now, MAX_WAIT_STEP);
            gate.admission([Loading], now);
        }
        assert_eq!(gate.admission([Ready], now), FirstShow::Admit);
        assert_eq!(gate.admission([Loading], now), FirstShow::Admit);
    }

    #[test]
    fn a_stall_adds_one_capped_step_to_the_wait() {
        let mut gate = FirstShowGate::default();
        let start = Instant::now();
        gate.admission([Loading], start);
        gate.admission([Loading], after(start, Duration::from_secs(600)));
        assert_eq!(gate.waited(), MAX_WAIT_STEP);
    }
}
