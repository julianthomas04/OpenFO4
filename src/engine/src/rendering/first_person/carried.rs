//! The weapon in the hand as the first-person view carries it: which one the player has equipped,
//! its model on the current body and whether the animation has it drawn.

use super::weapon::HeldWeapon;
use crate::rendering::texture_streaming::residency::TextureResidency;

/// A weapon model that can be taken out of sight without being unloaded and that asks for its
/// textures.
pub trait Holdable {
    fn set_hidden(&mut self, hidden: bool);
    fn note_texture_demand(&self, residency: &mut TextureResidency);
}

impl Holdable for HeldWeapon {
    fn set_hidden(&mut self, hidden: bool) {
        Self::set_hidden(self, hidden);
    }

    fn note_texture_demand(&self, residency: &mut TextureResidency) {
        Self::note_texture_demand(self, residency);
    }
}

/// What comes into the hand once the old weapon is holstered.
enum Handover<W> {
    Nothing,
    Weapon(W),
}

impl<W> Handover<W> {
    fn of(model: Option<W>) -> Self {
        model.map_or(Self::Nothing, Self::Weapon)
    }

    fn model(&self) -> Option<&W> {
        match self {
            Self::Nothing => None,
            Self::Weapon(model) => Some(model),
        }
    }

    fn into_model(self) -> Option<W> {
        match self {
            Self::Nothing => None,
            Self::Weapon(model) => Some(model),
        }
    }
}

/// The weapon in the hand. A change of the equipped weapon takes effect on the model when the
/// animation next draws or holsters, never before: the actor first plays the holster of the old
/// weapon, which stays in sight until its `WeaponHidden`.
pub struct CarriedWeapon<W = HeldWeapon> {
    /// The equipped weapon's form key; kept when its model could not load, so a failure is not
    /// retried every frame.
    equipped: Option<String>,
    /// The model in the hand.
    held: Option<W>,
    /// The newly equipped weapon's model, waiting for the old one to be holstered.
    pending: Option<Handover<W>>,
    /// Set by the animation's `WeaponShown` and `WeaponHidden`.
    drawn: bool,
}

impl<W> Default for CarriedWeapon<W> {
    fn default() -> Self {
        Self {
            equipped: None,
            held: None,
            pending: None,
            drawn: false,
        }
    }
}

impl<W: Holdable> CarriedWeapon<W> {
    pub fn equipped(&self) -> Option<&str> {
        self.equipped.as_deref()
    }

    pub fn held_mut(&mut self) -> Option<&mut W> {
        self.held.as_mut()
    }

    /// Asks for the textures of every loaded model: the one in the hand and the one waiting for
    /// the old weapon's holster, whose textures should already be loading by the time it takes
    /// the hand.
    pub fn note_texture_demand(&self, residency: &mut TextureResidency) {
        for model in self.models() {
            model.note_texture_demand(residency);
        }
    }

    fn models(&self) -> impl Iterator<Item = &W> {
        self.held
            .iter()
            .chain(self.pending.as_ref().and_then(Handover::model))
    }

    /// The animation drew or holstered the weapon: a waiting new weapon takes the hand first.
    /// Returns the models that left it, to be retired.
    #[must_use]
    pub fn set_drawn(&mut self, drawn: bool) -> Vec<W> {
        self.drawn = drawn;
        let mut retired = Vec::new();
        if let Some(next) = self.pending.take() {
            retired.extend(self.set_held(next.into_model()));
        }
        if let Some(held) = &mut self.held {
            held.set_hidden(!drawn);
        }
        retired
    }

    /// The weapon in the hand changed to `equipped`, whose model is `next` (`None` when it has
    /// none to show, or nothing is equipped). While the old weapon is in sight, the new one waits
    /// for its holster; otherwise it takes the hand at once. Returns the models that left it.
    #[must_use]
    pub fn change_to(&mut self, equipped: Option<String>, next: Option<W>) -> Vec<W> {
        self.equipped = equipped;
        let mut retired: Vec<W> = self
            .pending
            .take()
            .and_then(Handover::into_model)
            .into_iter()
            .collect();
        if self.drawn && self.held.is_some() {
            self.pending = Some(Handover::of(next));
        } else {
            // Nothing of the old weapon is in sight, so the animation's next draw is what shows
            // the new one.
            self.drawn = false;
            retired.extend(self.set_held(next));
        }
        retired
    }

    /// Replaces the model for the weapon equipped now, with the body that carries it: in the
    /// hand at once, as the old model belongs to the previous body. Returns the models that left.
    #[must_use]
    pub fn rebuild(&mut self, held: Option<W>) -> Vec<W> {
        let mut retired: Vec<W> = self
            .pending
            .take()
            .and_then(Handover::into_model)
            .into_iter()
            .collect();
        retired.extend(self.set_held(held));
        retired
    }

    fn set_held(&mut self, mut held: Option<W>) -> Option<W> {
        if let Some(held) = &mut held {
            held.set_hidden(!self.drawn);
        }
        std::mem::replace(&mut self.held, held)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rendering::gpu_driven::TextureHandle;
    use crate::rendering::texture_streaming::ResidencyPolicy;
    use crate::rendering::texture_streaming::demand::FULL_DETAIL;

    #[derive(Debug, PartialEq)]
    struct Model {
        name: &'static str,
        hidden: bool,
    }

    impl Holdable for Model {
        fn set_hidden(&mut self, hidden: bool) {
            self.hidden = hidden;
        }

        fn note_texture_demand(&self, residency: &mut TextureResidency) {
            residency.note_full_detail([texture_of(self.name)]);
        }
    }

    const NAMES: [&str; 3] = ["pistol", "rifle", "shotgun"];

    fn texture_of(name: &str) -> TextureHandle {
        let slot = NAMES.iter().position(|known| *known == name).unwrap();
        TextureHandle {
            slot: u32::try_from(slot).unwrap(),
            generation: 1,
        }
    }

    fn demanded_names(carried: &CarriedWeapon<Model>) -> Vec<&'static str> {
        let mut residency = TextureResidency::new(
            ResidencyPolicy {
                global_skip: 0,
                max_anisotropy: 16,
            },
            "no-such-asset-root",
        );
        carried.note_texture_demand(&mut residency);
        NAMES
            .into_iter()
            .filter(|name| residency.sweep_demand(texture_of(name).slot) == FULL_DETAIL)
            .collect()
    }

    #[allow(
        clippy::unnecessary_wraps,
        reason = "the models are handed over as options"
    )]
    fn model(name: &'static str) -> Model {
        Model {
            name,
            hidden: false,
        }
    }

    fn assert_none_left(retired: &[Model]) {
        assert_eq!(names(retired), Vec::<&str>::new());
    }

    fn names(models: &[Model]) -> Vec<&'static str> {
        models.iter().map(|model| model.name).collect()
    }

    fn in_hand(carried: &mut CarriedWeapon<Model>) -> Option<(&'static str, bool)> {
        carried.held_mut().map(|held| (held.name, held.hidden))
    }

    /// A pistol equipped and drawn.
    fn drawn_pistol() -> CarriedWeapon<Model> {
        let mut carried = CarriedWeapon::default();
        assert_none_left(&carried.change_to(Some("pistol".into()), Some(model("pistol"))));
        assert_none_left(&carried.set_drawn(true));
        carried
    }

    #[test]
    fn a_new_model_in_the_hand_stays_hidden_until_the_animation_draws_it() {
        let mut carried = CarriedWeapon::default();
        let retired = carried.change_to(Some("pistol".into()), Some(model("pistol")));
        assert_none_left(&retired);
        assert_eq!(carried.equipped(), Some("pistol"));
        assert_eq!(in_hand(&mut carried), Some(("pistol", true)));

        assert_none_left(&carried.set_drawn(true));
        assert_eq!(in_hand(&mut carried), Some(("pistol", false)));
    }

    #[test]
    fn holstering_hides_the_model_and_drawing_shows_it_again() {
        let mut carried = drawn_pistol();
        assert_none_left(&carried.set_drawn(false));
        assert_eq!(in_hand(&mut carried), Some(("pistol", true)));
        assert_none_left(&carried.set_drawn(true));
        assert_eq!(in_hand(&mut carried), Some(("pistol", false)));
    }

    #[test]
    fn a_drawn_weapon_stays_in_sight_through_its_holster_and_the_new_one_shows_when_drawn() {
        let mut carried = drawn_pistol();
        let retired = carried.change_to(Some("rifle".into()), Some(model("rifle")));
        assert!(
            retired.is_empty(),
            "the old weapon is still being holstered"
        );
        assert_eq!(carried.equipped(), Some("rifle"));
        assert_eq!(in_hand(&mut carried), Some(("pistol", false)));

        let retired = carried.set_drawn(false);
        assert_eq!(names(&retired), ["pistol"]);
        assert_eq!(in_hand(&mut carried), Some(("rifle", true)));

        assert_none_left(&carried.set_drawn(true));
        assert_eq!(in_hand(&mut carried), Some(("rifle", false)));
    }

    #[test]
    fn a_holstered_weapon_gives_way_to_the_new_one_at_once() {
        let mut carried = drawn_pistol();
        let _ = carried.set_drawn(false);
        let retired = carried.change_to(Some("rifle".into()), Some(model("rifle")));
        assert_eq!(names(&retired), ["pistol"]);
        assert_eq!(in_hand(&mut carried), Some(("rifle", true)));
    }

    #[test]
    fn a_new_weapon_that_is_drawn_before_any_holster_event_still_takes_the_hand() {
        let mut carried = drawn_pistol();
        let _ = carried.change_to(Some("rifle".into()), Some(model("rifle")));
        let retired = carried.set_drawn(true);
        assert_eq!(names(&retired), ["pistol"]);
        assert_eq!(in_hand(&mut carried), Some(("rifle", false)));
    }

    #[test]
    fn unequipping_keeps_the_drawn_weapon_until_it_is_holstered() {
        let mut carried = drawn_pistol();
        let retired = carried.change_to(None, None);
        assert_none_left(&retired);
        assert_eq!(carried.equipped(), None);
        assert_eq!(in_hand(&mut carried), Some(("pistol", false)));

        let retired = carried.set_drawn(false);
        assert_eq!(names(&retired), ["pistol"]);
        assert_eq!(in_hand(&mut carried), None);
    }

    #[test]
    fn a_new_weapon_replacing_one_whose_model_failed_to_load_waits_for_the_draw() {
        let mut carried = CarriedWeapon::default();
        let _ = carried.change_to(Some("broken".into()), None);
        let _ = carried.set_drawn(true);
        let retired = carried.change_to(Some("rifle".into()), Some(model("rifle")));
        assert_none_left(&retired);
        assert_eq!(in_hand(&mut carried), Some(("rifle", true)));
    }

    #[test]
    fn unequipping_a_holstered_weapon_empties_the_hand_at_once() {
        let mut carried = drawn_pistol();
        let _ = carried.set_drawn(false);
        let retired = carried.change_to(None, None);
        assert_eq!(names(&retired), ["pistol"]);
        assert_eq!(in_hand(&mut carried), None);
    }

    #[test]
    fn a_second_change_during_the_holster_retires_the_model_that_never_came_into_the_hand() {
        let mut carried = drawn_pistol();
        let _ = carried.change_to(Some("rifle".into()), Some(model("rifle")));
        let retired = carried.change_to(Some("shotgun".into()), Some(model("shotgun")));
        assert_eq!(names(&retired), ["rifle"]);
        let retired = carried.set_drawn(false);
        assert_eq!(names(&retired), ["pistol"]);
        assert_eq!(in_hand(&mut carried), Some(("shotgun", true)));
    }

    #[test]
    fn a_model_that_did_not_load_leaves_the_hand_empty_after_the_holster_and_is_not_retried() {
        let mut carried = drawn_pistol();
        let _ = carried.change_to(Some("broken".into()), None);
        assert_eq!(carried.equipped(), Some("broken"));
        let retired = carried.set_drawn(false);
        assert_eq!(names(&retired), ["pistol"]);
        assert_eq!(in_hand(&mut carried), None);
    }

    #[test]
    fn demand_covers_the_model_in_the_hand_and_the_one_waiting_for_the_holster() {
        let mut carried = CarriedWeapon::default();
        assert_eq!(demanded_names(&carried), Vec::<&str>::new());

        let _ = carried.change_to(Some("pistol".into()), Some(model("pistol")));
        assert_eq!(demanded_names(&carried), ["pistol"]);

        let _ = carried.set_drawn(true);
        let _ = carried.change_to(Some("rifle".into()), Some(model("rifle")));
        assert_eq!(demanded_names(&carried), ["pistol", "rifle"]);

        let _ = carried.change_to(Some("shotgun".into()), Some(model("shotgun")));
        assert_eq!(
            demanded_names(&carried),
            ["pistol", "shotgun"],
            "a second change drops the model that never came into the hand"
        );

        let _ = carried.set_drawn(false);
        assert_eq!(demanded_names(&carried), ["shotgun"]);
    }

    #[test]
    fn a_handover_without_a_model_asks_for_no_textures() {
        let mut carried = drawn_pistol();
        let _ = carried.change_to(None, None);
        assert_eq!(demanded_names(&carried), ["pistol"]);
        let _ = carried.set_drawn(false);
        assert_eq!(demanded_names(&carried), Vec::<&str>::new());
    }

    #[test]
    fn rebuilding_for_a_new_body_replaces_the_model_at_once_and_keeps_its_drawn_state() {
        let mut carried = drawn_pistol();
        let _ = carried.change_to(Some("rifle".into()), Some(model("rifle")));
        let retired = carried.rebuild(Some(model("rifle")));
        assert_eq!(names(&retired), ["rifle", "pistol"]);
        assert_eq!(in_hand(&mut carried), Some(("rifle", false)));
        assert!(
            carried.set_drawn(false).is_empty(),
            "nothing is still waiting"
        );
    }
}
