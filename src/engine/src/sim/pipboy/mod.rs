//! Pip-Boy model: the gameplay-side state the Pip-Boy screen shows and its actions mutate. Pure data
//! (glam/std only). The render layer reads it through [`PipBoySnapshot`] and changes it only by
//! submitting [`PipBoyAction`]s as `SimCommand::PipBoy`.

pub mod actions;
pub mod catalog;
pub mod character;
pub mod map;
pub mod perks;
pub mod presence;
pub mod quests;
pub mod radio;
pub mod stats;
pub mod workshops;

#[cfg(test)]
pub(in crate::sim) mod test_support;

use std::collections::HashSet;
use std::sync::Arc;

use glam::Vec3;

use super::inventory::{Inventory, ItemId, SortMode};
use super::world_clock::GameClock;

pub use actions::{ActionEffects, DroppedStack, PipBoyAction, PipBoyActionError};
pub use catalog::PipBoyCatalog;
pub use character::{Character, Sex, Special};
pub use map::{MapMarker, MapMarkerId, MarkerDiscoveryStart, WorldMap, WorldMapProjection};
pub use perks::{OwnedPerks, PerkDefinition, PerkId};
pub use presence::PipBoyPresence;
pub use quests::{Quest, QuestId};
pub use radio::{Radio, StationId};
pub use stats::StatCategory;
pub use workshops::Settlement;

/// The bottle cap record (`Caps001`, a MISC record of `Fallout4.esm`): the game's currency, which
/// the player holds as [`PipBoyModel::caps`] and not as an inventory stack.
pub const CAPS_FORM_KEY: &str = "00000F:Fallout4.esm";

#[derive(Clone, Debug, PartialEq)]
pub struct PipBoyModel {
    pub open: bool,
    pub catalog: Arc<PipBoyCatalog>,
    pub character: Character,
    pub inventory: Inventory,
    pub caps: u32,
    pub carry_capacity: f32,
    /// Sort mode per category, indexed by `InventoryCategory as usize`.
    pub sort: [SortMode; 7],
    /// Components tagged for search (JUNK component view).
    pub tagged_components: Vec<String>,
    pub perks: OwnedPerks,
    pub quests: Vec<Quest>,
    pub settlements: Vec<Settlement>,
    pub stats: Vec<StatCategory>,
    pub radio: Radio,
    pub current_location: Option<String>,
    /// Engine-space position of the player-placed map marker.
    pub custom_marker: Option<Vec3>,
    /// The map markers the player has discovered; they start as the start switch says (every marker by
    /// default) until runtime discovery exists.
    pub discovered_markers: HashSet<MapMarkerId>,
    pub fast_travel_request: Option<MapMarkerId>,
    /// The item the player asked to examine; the engine consumes it.
    pub inspect_request: Option<ItemId>,
    /// The most recent rejected action, for the screen to report; cleared by the next accepted one.
    pub last_rejection: Option<PipBoyActionError>,
    /// How many rejections were stored so far; a repeated identical one still changes it, so the
    /// screen can show its text again.
    pub rejection_count: u64,
}

const STARTING_CARRY_CAPACITY: f32 = 200.0;
const STARTING_XP_FOR_NEXT_LEVEL: u32 = 200;

impl PipBoyModel {
    /// An empty model over `catalog`: nothing owned, every map marker known.
    pub fn new(catalog: Arc<PipBoyCatalog>) -> Self {
        Self::with_marker_discovery(catalog, MarkerDiscoveryStart::All)
    }

    /// An empty model over `catalog` that knows the map markers `discovery` says.
    pub fn with_marker_discovery(
        catalog: Arc<PipBoyCatalog>,
        discovery: MarkerDiscoveryStart,
    ) -> Self {
        let mut character = Character::default();
        character.special.0 = [character::SpecialValue { base: 1, bonus: 0 }; 7];
        character.progression = character::Progression {
            level: character::STARTING_LEVEL,
            xp_into_level: 0,
            xp_for_next_level: STARTING_XP_FOR_NEXT_LEVEL,
            unspent_perk_points: 0,
        };
        let mut model = Self {
            open: false,
            catalog,
            character,
            inventory: Inventory::default(),
            caps: 0,
            carry_capacity: STARTING_CARRY_CAPACITY,
            sort: [SortMode::default(); 7],
            tagged_components: Vec::new(),
            perks: OwnedPerks::default(),
            quests: Vec::new(),
            settlements: Vec::new(),
            stats: Vec::new(),
            radio: Radio::default(),
            current_location: None,
            custom_marker: None,
            discovered_markers: HashSet::new(),
            fast_travel_request: None,
            inspect_request: None,
            last_rejection: None,
            rejection_count: 0,
        };
        model.discover_start_markers(discovery);
        model
    }
}

/// Live player values the Pip-Boy shows next to the model (HP/AP bars, map arrow).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlayerVitals {
    pub hp: f32,
    pub hp_max: f32,
    pub ap: f32,
    pub ap_max: f32,
    /// Engine-space position of the soles; `None` until the player has spawned and while in an
    /// interior, where the world map has no player position.
    pub position: Option<Vec3>,
    /// Camera yaw, `PlayerInput::yaw` convention.
    pub heading_yaw: f32,
}

/// What the render layer reads each frame while the Pip-Boy is open.
#[derive(Clone, Copy, Debug)]
pub struct PipBoySnapshot<'a> {
    pub model: &'a PipBoyModel,
    /// The world clock's date and time, owned by the sim rather than the model.
    pub clock: GameClock,
    pub vitals: PlayerVitals,
}

#[cfg(test)]
mod tests {
    use super::test_support::empty_model;
    use super::*;

    #[test]
    fn a_new_model_is_empty_and_closed() {
        let model = empty_model();
        assert!(!model.open);
        assert_eq!(model.inventory.items, []);
        assert_eq!(model.quests, []);
        assert_eq!(model.settlements, []);
        assert_eq!(model.stats, []);
        assert_eq!(model.radio.stations, []);
        assert!(model.perks.0.is_empty());
        assert!(model.custom_marker.is_none());
        assert!(model.last_rejection.is_none());
    }

    #[test]
    fn a_new_character_starts_at_level_one_with_base_one_everywhere() {
        let model = empty_model();
        assert_eq!(model.character.progression.level, 1);
        assert_eq!(model.character.progression.unspent_perk_points, 0);
        for special in Special::ALL {
            assert_eq!(model.character.special.get(special).base, 1);
            assert_eq!(model.character.special.get(special).bonus, 0);
        }
        assert!(
            crate::sim::limb::Limb::ALL
                .iter()
                .all(|&limb| (model.character.limbs.get(limb) - 1.0).abs() < f32::EPSILON)
        );
    }
}
