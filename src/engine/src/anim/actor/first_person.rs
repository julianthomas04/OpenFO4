//! The first-person player's graph family: the names its graphs read and raise, and the converted
//! assets one animator of it needs (root graph, subgraphs of the player race, clips).

use std::sync::Arc;

use super::animator::{ActorAnimator, AnimatorAssets, AnimatorError};
use super::bindings::{
    AnnotationBindings, GraphBindings, LocomotionBindings, LookBindings, PipboyBindings,
    WeaponBindings,
};
use super::outputs::FootMark;
use crate::anim::behavior::{CompileError, compile};
use crate::anim::character_assets::{
    CharacterAssetsError, FIRST_PERSON_ASSETS_DIR, SkeletonLoadError,
};
use crate::anim::clip_library::ClipLibrary;
use crate::anim::skeleton::Skeleton;
use crate::anim::subgraphs::{
    BehaviorFileError, BehaviorFiles, ClipCatalog, Perspective, SubgraphError, SubgraphSelector,
};
use crate::assets::db::DbClient;
use crate::bethesda_space::UNITS_FROM_ENGINE;

/// The first-person unit below the meshes folder, as graphs and race data name it.
const UNIT: &str = r"Actors\Character\_1stPerson";
/// The character unit that holds the graphs furniture's race data names, shared with the other
/// character units.
const SHARED_UNIT: &str = r"Actors\Character";
/// The unit's animation folder, as the race's animation paths name it.
const ANIMATIONS_ROOT: &str = r"Actors\Character\_1stPerson\Animations";
const CHARACTER_FILE: &str = r"Characters\FirstPerson.hkx";
/// Editor id of the player's race.
/// The editor id of the player's race.
pub const PLAYER_RACE: &str = "HumanRace";

/// Seeds the player's graph choices (random start states such as the idle fidgets) in a replay, so
/// equal input replays to equal animation; the game has one first-person player, so no other
/// actor draws from this sequence.
const PLAYER_GRAPH_SEED: u64 = 0x4650_5F49_444C_4531;

/// Where the player's graph choices come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GraphSeed {
    /// The same choices every run, for input replays and tests that name no seed.
    Fixed,
    /// Choices of their own in every session, as each game session shows its own idle sequence.
    PerSession,
    /// The value a developer asked for to reproduce or compare a replay.
    Requested(u64),
}

impl GraphSeed {
    fn value(self) -> u64 {
        match self {
            Self::Fixed => PLAYER_GRAPH_SEED,
            Self::PerSession => session_entropy(),
            Self::Requested(seed) => seed,
        }
    }
}

/// A value from the system's entropy source: the standard library seeds every `RandomState`
/// from it, and each new one hashes differently.
fn session_entropy() -> u64 {
    use std::hash::BuildHasher;
    std::collections::hash_map::RandomState::new().hash_one(PLAYER_GRAPH_SEED)
}

/// What `fControllerXRaw` and `fControllerYRaw` hold at a full look input: the saturation value
/// logged from the original's graph variables in the running game (`GetAnimationVariableFloat`
/// during clipped turns read exactly ±100.000). No setting was found that holds it.
const CONTROLLER_RAW_AT_CLIP: f32 = 100.0;

/// `TurnDelta` is the turn rate in degrees per second, as logged from the original's graph
/// variable in the running game.
const TURN_DELTA_PER_RADIAN_PER_SECOND: f32 = 180.0 / std::f32::consts::PI;

pub const FIRST_PERSON_BINDINGS: GraphBindings = GraphBindings {
    locomotion: LocomotionBindings {
        speed_variables: &["Speed", "SpeedSmoothed", "FirstPersonSpeedSmoothed"],
        speed_scale: UNITS_FROM_ENGINE,
        speed_smoothing_seconds: 0.1,
        moving_threshold: 1.0,
        direction_variables: &["Direction", "DirectionSmoothed"],
        moving_sync: "iSyncIdleLocomotion",
        move_start: "moveStart",
        move_stop: "moveStop",
        sprint_variable: "IsSprinting",
        sprint_sync: "iSyncSprintState",
        sprint_start: "sprintStart",
        sprint_stop: "sprintStop",
        sneak_variable: "iIsInSneak",
        sneak_start: "sneakStart",
        sneak_stop: "sneakStop",
        airborne_variable: "isJumping",
        jump_sync: "iSyncJumpState",
        jump_sync_grounded: 0,
        jump_sync_falling: 2,
        // Also from a run: the weapon graphs (`GunBehavior`, `MeleeBehavior`) take off only on
        // `jumpStart` and know no `jumpStartFromRun`, and the unarmed graph (`MTBehavior`) enters
        // the same take-off state on either event.
        jump_start: "jumpStart",
        jump_fall: "jumpFall",
        jump_land: "jumpLand",
    },
    // The original leaves its other look variables at rest in first person (logged:
    // `fControllerXSum` and `fControllerYSum` 0.5, `PitchDeltaSmoothed` 0). Of them only
    // `TurnDeltaSmoothed` and `PitchDeltaSmoothed` are read, by the 10mm graph's
    // `VatsSpinningState`, which only `vatsSpinningStart` enters.
    look: LookBindings {
        turn_input_variables: &["fControllerXRaw"],
        pitch_input_variables: &["fControllerYRaw"],
        input_scale: CONTROLLER_RAW_AT_CLIP,
        // Logged in the original's graph: positive turning left.
        turn_left_rate_variables: &["TurnDelta"],
        rate_scale: TURN_DELTA_PER_RADIAN_PER_SECOND,
    },
    constants: &[("IsFirstPerson", 1.0), ("IsPlayer", 1.0), ("bEquipOk", 1.0)],
    weapon: WeaponBindings {
        draw_state_sync: "iSyncWeaponDrawState",
        draw_sync_normal: 1,
        equip: "weapEquip",
        unequip: "unEquip",
        shown: "weaponDraw",
        hidden: &["weaponSheathe", "weapUnequip"],
        base_state: "g_archetypeBaseStateStart",
    },
    pipboy: PipboyBindings {
        open: "g_pipboyOpen",
        close: "pipboyClose",
        raised: "pipboyOpened",
        lowered: "ReevaluateGraphState",
    },
    annotations: AnnotationBindings {
        footsteps: &[
            ("FootLeft", FootMark::Left),
            ("FootRight", FootMark::Right),
            ("FootSprintLeft", FootMark::SprintLeft),
            ("FootSprintRight", FootMark::SprintRight),
            ("JumpUp", FootMark::JumpUp),
            ("JumpDown", FootMark::JumpDown),
        ],
        sound_prefixes: &["SoundPlay.", "SoundPlay:"],
    },
    movement_type_prefix: "iState_",
};

const REINSTALL: &str = "re-run the installer";

#[derive(Debug, thiserror::Error)]
pub enum FirstPersonAnimationError {
    #[error("first-person clips: {0}")]
    Clips(#[from] CharacterAssetsError),
    #[error("first-person skeleton: {0}")]
    Skeleton(#[from] SkeletonLoadError),
    #[error("first-person behavior files: {0}")]
    Files(#[from] BehaviorFileError),
    #[error("character file '{file}' names no root behavior; {REINSTALL}")]
    NoRootBehavior { file: String },
    #[error("first-person root behavior: {0}; {REINSTALL}")]
    Compile(Box<CompileError>),
    #[error("cannot read the player race from the database: {0:#}")]
    Database(anyhow::Error),
    #[error("the database table 'races' has no race '{PLAYER_RACE}'; {REINSTALL}")]
    NoPlayerRace,
    #[error("{0}; {REINSTALL}")]
    Subgraphs(#[from] SubgraphError),
    #[error("{0} (database table 'race_subgraphs'); {REINSTALL}")]
    Animator(#[from] AnimatorError),
}

/// The first-person player's animator, and the skeleton its poses follow.
pub struct FirstPersonAnimation {
    pub animator: Box<ActorAnimator>,
    /// Bodies drawn with these poses must be skinned to this skeleton: the converted one plus the
    /// bones of the clips' rig it lacks, so the graphs' bone references and the clips' weapon
    /// tracks all resolve.
    pub skeleton: Arc<Skeleton>,
}

/// Loads the first-person graphs, the player race's subgraphs and the first-person clips below
/// `asset_root`, and starts the animator unarmed, its choices seeded as `seed` says.
pub fn load_first_person_animation(
    asset_root: &str,
    db: &DbClient,
    seed: GraphSeed,
) -> Result<FirstPersonAnimation, FirstPersonAnimationError> {
    let seed_value = seed.value();
    tracing::info!("player graph seed {seed_value}");
    let library = ClipLibrary::open(asset_root, FIRST_PERSON_ASSETS_DIR)?;
    let skeleton = Arc::new(library.load_rig_skeleton()?);

    let mut files = BehaviorFiles::open(asset_root, UNIT)?;
    if let Err(error) = files.include_shared_behaviors(SHARED_UNIT) {
        tracing::warn!("first-person animation: furniture graphs are unavailable: {error}");
    }
    let character = files.character(CHARACTER_FILE)?;
    let root_name =
        character
            .behavior
            .clone()
            .ok_or_else(|| FirstPersonAnimationError::NoRootBehavior {
                file: character.file.clone(),
            })?;
    let root_file = files.load_behavior(&root_name)?;
    let project = files.project().clone();
    let root = compile(
        &root_file,
        Some(&character),
        Some(&project),
        &skeleton,
        &mut files,
    )
    .map_err(|error| FirstPersonAnimationError::Compile(Box::new(error)))?;
    root.report().log("first-person root graph");

    let race = db
        .get_race_form_key(PLAYER_RACE)
        .map_err(FirstPersonAnimationError::Database)?
        .ok_or(FirstPersonAnimationError::NoPlayerRace)?;
    let selector = SubgraphSelector::load(db, &race)?;
    let animator = Box::new(ActorAnimator::new(
        Arc::new(root),
        AnimatorAssets {
            seed: seed_value,
            selector,
            perspective: Perspective::First,
            actor_keywords: Vec::new(),
            behaviors: Box::new(files),
            clips: Box::new(ClipCatalog::new(
                library,
                Arc::clone(&skeleton),
                ANIMATIONS_ROOT,
            )),
        },
        FIRST_PERSON_BINDINGS,
    )?);
    Ok(FirstPersonAnimation { animator, skeleton })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fixed_seed_is_the_default_player_seed() {
        assert_eq!(GraphSeed::Fixed.value(), PLAYER_GRAPH_SEED);
    }

    #[test]
    fn every_per_session_seed_is_drawn_anew_a_seed_of_its_own() {
        let (first, second) = (GraphSeed::PerSession.value(), GraphSeed::PerSession.value());
        assert_ne!(first, second);
        assert_ne!(first, PLAYER_GRAPH_SEED);
    }

    #[test]
    fn a_requested_seed_is_used_as_given() {
        assert_eq!(GraphSeed::Requested(42).value(), 42);
        assert_eq!(GraphSeed::Requested(0).value(), 0);
        assert_eq!(GraphSeed::Requested(u64::MAX).value(), u64::MAX);
    }
}
