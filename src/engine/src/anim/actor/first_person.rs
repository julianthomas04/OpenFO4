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
/// The unit's animation folder, as the race's animation paths name it.
const ANIMATIONS_ROOT: &str = r"Actors\Character\_1stPerson\Animations";
const CHARACTER_FILE: &str = r"Characters\FirstPerson.hkx";
/// Editor id of the player's race.
/// The editor id of the player's race.
pub const PLAYER_RACE: &str = "HumanRace";

/// Graph look units per radian per second: degrees per second. UNCALIBRATED: the graphs saturate
/// their turn and pitch blends at a few hundred units, which degrees per second of a brisk mouse
/// turn reach; the scale of the original input is unconfirmed.
const LOOK_UNITS_PER_RADIAN_PER_SECOND: f32 = 180.0 / std::f32::consts::PI;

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
    look: LookBindings {
        turn_variables: &["fControllerXRaw"],
        // Assumed from the 10mm's graph (`GunBehavior`), which only agrees with itself if
        // `TurnDelta` is positive turning left: its blends over `fControllerXRaw` put the right
        // turn at +800 (`LookOffsetBlend`), those over `TurnDelta` put it at -300
        // (`LookOffsetBlend03`) and -400 (`WPNTurnRightJiggleAdd Blend`), and the left turn
        // jiggle, entered once the left turn clip of `LookOffsetBlend` ends, blends in towards
        // `TurnDelta` +400.
        turn_left_variables: &["TurnDelta"],
        pitch_variables: &["fControllerYRaw"],
        scale: LOOK_UNITS_PER_RADIAN_PER_SECOND,
    },
    constants: &[("IsFirstPerson", 1.0), ("IsPlayer", 1.0), ("bEquipOk", 1.0)],
    weapon: WeaponBindings {
        draw_state_sync: "iSyncWeaponDrawState",
        draw_sync_normal: 1,
        draw_sync_drawn: 2,
        equip: "weapEquip",
        unequip: "unEquip",
        shown: "weaponDraw",
        shown_events_per_draw: 2,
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
/// `asset_root`, and starts the animator unarmed.
pub fn load_first_person_animation(
    asset_root: &str,
    db: &DbClient,
) -> Result<FirstPersonAnimation, FirstPersonAnimationError> {
    let library = ClipLibrary::open(asset_root, FIRST_PERSON_ASSETS_DIR)?;
    let skeleton = Arc::new(library.load_rig_skeleton()?);

    let mut files = BehaviorFiles::open(asset_root, UNIT)?;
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
