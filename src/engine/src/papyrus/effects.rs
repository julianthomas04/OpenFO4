//! The boundary to the host: what scripts may ask about the world and what they ask it to do.

use super::controls::ControlSet;
use super::scheduler::LatentToken;

/// How the host names a form: its own id when it has one, and the textual form key.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HostIdentity {
    pub host_id: Option<u64>,
    pub key: String,
}

/// A form the host knows, with the native script type of its kind (`ObjectReference`, `Actor`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostForm {
    pub identity: HostIdentity,
    pub native_type: String,
}

/// Whether an actor is in furniture, as `Actor.GetSitState` answers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SitState {
    NotSitting,
    SittingDown,
    WantsToStand,
}

impl SitState {
    /// The number the script sees.
    pub fn papyrus_value(self) -> i32 {
        match self {
            Self::NotSitting => 0,
            Self::SittingDown => 2,
            Self::WantsToStand => 4,
        }
    }
}

/// Read-only questions the natives ask the host. One production implementation in the engine,
/// one fake in the tests: the virtual machine must not depend on engine state.
pub trait HostView {
    fn player(&self) -> Option<HostForm>;
    fn is_enabled(&self, form: &HostIdentity) -> bool;
    /// The reference linked to `form`, through `keyword` or through the unnamed link.
    fn linked_ref(&self, form: &HostIdentity, keyword: Option<&HostIdentity>) -> Option<HostForm>;
    fn is_3d_loaded(&self, form: &HostIdentity) -> bool;
    fn is_in_combat(&self, form: &HostIdentity) -> bool;
    fn is_destroyed(&self, form: &HostIdentity) -> bool;
    fn sit_state(&self, form: &HostIdentity) -> SitState;
    /// Whether an actor is in the furniture `form`.
    fn is_furniture_in_use(&self, form: &HostIdentity) -> bool;
    /// The base form of the reference `form`, typed as the scripts know it; `None` for a reference
    /// the host has no base for.
    fn base_object(&self, form: &HostIdentity) -> Option<HostForm>;
}

/// A sound a script asks to play.
#[derive(Debug, Clone, Copy)]
pub struct SoundRequest<'a> {
    /// The script that asks, for the error that says which script could not play it.
    pub script: &'a str,
    /// The sound descriptor.
    pub sound: &'a HostIdentity,
    /// The reference it sounds from; none for the listener.
    pub source: Option<&'a HostIdentity>,
}

/// A sound the host started.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StartedSound {
    /// The instance id scripts stop and turn down by, from 1 and never 0. A host with no audio
    /// device gives a sound it only times an id too, and nothing plays.
    pub id: i32,
    /// How long it plays; none when it loops.
    pub seconds: Option<f32>,
}

/// The sounds scripts start. A call answers at once, so a script learns whether the sound started.
pub trait SoundHost {
    /// Starts the sound; none when it could not start (the host reported why).
    fn play(&mut self, request: &SoundRequest<'_>) -> Option<StartedSound>;
    /// Cuts the instance; an unknown or finished one is ignored.
    fn stop(&mut self, id: i32);
    /// Sets the volume (0 to 1) of the instance; an unknown or finished one is ignored.
    fn set_volume(&mut self, id: i32, volume: f32);
}

/// The host of a run without sounds: nothing starts.
pub struct NoSounds;

impl SoundHost for NoSounds {
    fn play(&mut self, _: &SoundRequest<'_>) -> Option<StartedSound> {
        None
    }

    fn stop(&mut self, _: i32) {}

    fn set_volume(&mut self, _: i32, _: f32) {}
}

/// What a script asks the host to do. Effects come out of a run in the order they were made.
#[derive(Debug, Clone, PartialEq)]
pub enum ScriptEffect {
    Notify(String),
    Trace {
        text: String,
        severity: i32,
    },
    MessageBox(String),
    PlayAnimation {
        target: HostIdentity,
        name: String,
    },
    /// A latent call: the script waits until the host completes `token` with whether the event
    /// came. `caller` names the waiting script function as `Script.Function`.
    PlayAnimationAndWait {
        target: HostIdentity,
        name: String,
        event: String,
        token: LatentToken,
        caller: String,
    },
    /// `default_processing_only`: the target does its default activation without telling its
    /// own scripts.
    Activate {
        target: HostIdentity,
        activator: Option<HostIdentity>,
        default_processing_only: bool,
    },
    SetEnabled {
        target: HostIdentity,
        enabled: bool,
    },
    BlockActivation {
        target: HostIdentity,
        blocked: bool,
        hide_text: bool,
    },
    SetDestroyed {
        target: HostIdentity,
        destroyed: bool,
    },
    /// The player controls that are off now, the union over every live `InputEnableLayer`; sent
    /// whenever that set changes, so the latest one is the one in force.
    SetDisabledControls(ControlSet),
    /// The screen fades as `Game.FadeOutGame` asked; the host times it.
    FadeScreen(ScreenFadeRequest),
    /// The sky weather becomes `weather` now. `hold` is `Weather.ForceActive`'s `abOverride`:
    /// the script wants it to stay until released.
    ForceWeather {
        weather: HostIdentity,
        hold: bool,
    },
    SetOpen {
        target: HostIdentity,
        open: bool,
    },
    MoveReference {
        subject: HostIdentity,
        target: HostIdentity,
        offset: [f32; 3],
        match_rotation: bool,
    },
    /// The script waits in `PlayAndWait` until the host completes `token`; the instance `id`
    /// plays for `seconds`, or until it is cut when it loops (`None`).
    SoundWait {
        token: LatentToken,
        id: i32,
        seconds: Option<f32>,
    },
    /// A script stopped the instance `id`: whoever waits for it did not hear it to its end.
    SoundStopped {
        id: i32,
    },
}

/// The colour a scripted screen fade goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FadeColour {
    Black,
    White,
}

/// One call of `Game.FadeOutGame`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScreenFadeRequest {
    /// Towards the colour when true, back to the picture when false.
    pub fading_out: bool,
    pub colour: FadeColour,
    pub delay_seconds: f32,
    pub duration_seconds: f32,
    pub stay_faded: bool,
}

/// Why the quest system refused a call. A native logs it once and answers the default of its
/// return type.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum QuestHostError {
    /// The key names no form of the kind the call needs.
    #[error("{0} is not known to the quest system")]
    UnknownForm(String),
    /// The quest system knows the form but refuses the call; the text is its own explanation.
    #[error("{0}")]
    Refused(String),
}

pub type QuestResult<T> = Result<T, QuestHostError>;

/// Read-only access to script variables for the conditions the quest system evaluates while it
/// runs a call. Int, Float and Bool variables answer as `f32` (Bool as 0 or 1); anything else, a
/// missing variable or a script without an instance answers `None`.
pub trait VariableReader {
    /// The variable on the scripts attached to the quest, whichever script declares it.
    fn quest_variable(&self, quest: &HostIdentity, variable: &str) -> Option<f32>;
    /// The variable of the named script attached to the reference.
    fn reference_variable(
        &self,
        reference: &HostIdentity,
        script: &str,
        variable: &str,
    ) -> Option<f32>;
}

/// Why the player's inventory refused a call. Each variant is its own cause; the machine logs the
/// text once with the native's name in front.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HostInventoryError {
    #[error("no inventory is connected")]
    NoInventory,
    #[error("{form} has no catalog entry")]
    UnknownItem { form: String },
    #[error("the player holds no {form}")]
    NotHeld { form: String },
    #[error("the player holds {held} of {form}, {requested} were asked")]
    InsufficientUnits {
        form: String,
        requested: u32,
        held: u32,
    },
    #[error("{form} cannot be equipped")]
    NotEquippable { form: String },
    #[error("{form} is not equipped")]
    NotEquipped { form: String },
    #[error("{count} is not a count of units")]
    InvalidCount { count: i32 },
    #[error("{form} would exceed the largest stack")]
    CountOverflow { form: String },
    #[error("caps cannot be removed by a script yet")]
    CapsUnsupported,
    #[error("{form} is not held, and equipping an item that is not held is pending a source")]
    EquipNotHeldPendingSource { form: String },
    #[error("{reason}")]
    Refused { reason: String },
}

pub type InventoryResult<T> = Result<T, HostInventoryError>;

/// The player's inventory as the natives change it, by the item's identity. The natives have
/// checked that the call is the player's; a host without an inventory refuses every call.
pub trait InventoryHost {
    fn add_player_item(&mut self, _item: &HostIdentity, _count: u32) -> InventoryResult<()> {
        Err(HostInventoryError::NoInventory)
    }
    fn remove_player_item(&mut self, _item: &HostIdentity, _count: u32) -> InventoryResult<()> {
        Err(HostInventoryError::NoInventory)
    }
    fn equip_player_item(&mut self, _item: &HostIdentity) -> InventoryResult<()> {
        Err(HostInventoryError::NoInventory)
    }
    fn unequip_player_item(&mut self, _item: &HostIdentity) -> InventoryResult<()> {
        Err(HostInventoryError::NoInventory)
    }
}
/// The quest, alias and global variable operations the natives call. Every method works at once
/// and answers at once, so a read after a write in the same function sees the write. Aliases are
/// named by their own key, a reference or location by its identity; a reference handed in carries
/// its native type, and one handed out does too, so a cast to `Actor` works on it.
///
/// A write that evaluates conditions gets a [`VariableReader`] over the machine's scripts.
pub trait QuestHost: InventoryHost {
    // Quest run state
    fn quest_start(
        &mut self,
        quest: &HostIdentity,
        variables: &dyn VariableReader,
    ) -> QuestResult<()>;
    fn quest_stop(
        &mut self,
        quest: &HostIdentity,
        variables: &dyn VariableReader,
    ) -> QuestResult<()>;
    fn quest_reset(
        &mut self,
        quest: &HostIdentity,
        variables: &dyn VariableReader,
    ) -> QuestResult<()>;
    fn quest_is_running(&self, quest: &HostIdentity) -> QuestResult<bool>;
    fn quest_is_starting(&self, quest: &HostIdentity) -> QuestResult<bool>;
    fn quest_is_stopping(&self, quest: &HostIdentity) -> QuestResult<bool>;
    fn quest_is_stopped(&self, quest: &HostIdentity) -> QuestResult<bool>;
    fn quest_is_active(&self, quest: &HostIdentity) -> QuestResult<bool>;
    fn quest_is_completed(&self, quest: &HostIdentity) -> QuestResult<bool>;
    fn quest_set_active(&mut self, quest: &HostIdentity, active: bool) -> QuestResult<()>;
    fn quest_complete_quest(
        &mut self,
        quest: &HostIdentity,
        variables: &dyn VariableReader,
    ) -> QuestResult<()>;

    // Stages
    fn quest_current_stage_id(&self, quest: &HostIdentity) -> QuestResult<i32>;
    fn quest_is_stage_done(&self, quest: &HostIdentity, stage: i32) -> QuestResult<bool>;
    fn quest_set_current_stage_id(
        &mut self,
        quest: &HostIdentity,
        stage: i32,
        variables: &dyn VariableReader,
    ) -> QuestResult<()>;

    // Objectives
    fn quest_has_objective(&self, quest: &HostIdentity, objective: i32) -> QuestResult<bool>;
    fn quest_is_objective_displayed(
        &self,
        quest: &HostIdentity,
        objective: i32,
    ) -> QuestResult<bool>;
    fn quest_is_objective_completed(
        &self,
        quest: &HostIdentity,
        objective: i32,
    ) -> QuestResult<bool>;
    fn quest_is_objective_failed(&self, quest: &HostIdentity, objective: i32) -> QuestResult<bool>;
    fn quest_set_objective_displayed(
        &mut self,
        quest: &HostIdentity,
        objective: i32,
        displayed: bool,
        force: bool,
    ) -> QuestResult<()>;
    fn quest_set_objective_completed(
        &mut self,
        quest: &HostIdentity,
        objective: i32,
        completed: bool,
    ) -> QuestResult<()>;
    fn quest_set_objective_failed(
        &mut self,
        quest: &HostIdentity,
        objective: i32,
        failed: bool,
    ) -> QuestResult<()>;
    fn quest_complete_all_objectives(&mut self, quest: &HostIdentity) -> QuestResult<()>;
    fn quest_fail_all_objectives(&mut self, quest: &HostIdentity) -> QuestResult<()>;

    // Aliases of a quest, and quest text
    /// The alias object of a quest, with the native type of its kind (`ReferenceAlias`,
    /// `RefCollectionAlias` or `LocationAlias`).
    fn quest_alias(&self, quest: &HostIdentity, alias_id: i32) -> QuestResult<HostForm>;
    /// Whether the global is in the quest's text globals, after snapshotting it when it is.
    fn quest_update_current_instance_global(
        &mut self,
        quest: &HostIdentity,
        global: &HostIdentity,
    ) -> QuestResult<bool>;

    // Every alias
    fn alias_owning_quest(&self, alias: &HostIdentity) -> QuestResult<HostForm>;

    // Reference aliases
    fn ref_alias_reference(&self, alias: &HostIdentity) -> QuestResult<Option<HostForm>>;
    fn ref_alias_force_ref_to(
        &mut self,
        alias: &HostIdentity,
        reference: &HostForm,
    ) -> QuestResult<()>;
    fn ref_alias_clear(&mut self, alias: &HostIdentity) -> QuestResult<()>;
    fn ref_alias_apply_to_ref(
        &mut self,
        alias: &HostIdentity,
        reference: &HostIdentity,
    ) -> QuestResult<()>;
    fn ref_alias_remove_from_ref(
        &mut self,
        alias: &HostIdentity,
        reference: &HostIdentity,
    ) -> QuestResult<()>;

    // Location aliases
    fn location_alias_location(&self, alias: &HostIdentity) -> QuestResult<Option<HostForm>>;
    fn location_alias_force_location_to(
        &mut self,
        alias: &HostIdentity,
        location: &HostIdentity,
    ) -> QuestResult<()>;
    fn location_alias_clear(&mut self, alias: &HostIdentity) -> QuestResult<()>;

    // Collection aliases
    fn collection_count(&self, alias: &HostIdentity) -> QuestResult<i32>;
    fn collection_get_at(&self, alias: &HostIdentity, index: i32) -> QuestResult<HostForm>;
    fn collection_find(
        &self,
        alias: &HostIdentity,
        reference: &HostIdentity,
    ) -> QuestResult<Option<i32>>;
    fn collection_add_ref(&mut self, alias: &HostIdentity, reference: &HostForm)
    -> QuestResult<()>;
    fn collection_remove_ref(
        &mut self,
        alias: &HostIdentity,
        reference: &HostIdentity,
    ) -> QuestResult<()>;
    fn collection_remove_all(&mut self, alias: &HostIdentity) -> QuestResult<()>;

    // Global variables
    fn global_value(&self, global: &HostIdentity) -> QuestResult<f32>;
    fn set_global_value(&mut self, global: &HostIdentity, value: f32) -> QuestResult<()>;

    // Sight
    /// Whether `source` has a direct line of sight to `target`: geometry only, with no field of
    /// view. False when the host cannot look from `source` or at `target`.
    fn has_direct_los(&self, source: &HostIdentity, target: &HostIdentity) -> bool;

    // Scenes; a host without them knows no scene.
    fn scene_start(&mut self, scene: &HostIdentity, _: &dyn VariableReader) -> QuestResult<()> {
        unknown(scene)
    }
    fn scene_stop(&mut self, scene: &HostIdentity) -> QuestResult<()> {
        unknown(scene)
    }
    fn scene_is_playing(&self, scene: &HostIdentity) -> QuestResult<bool> {
        unknown(scene)
    }
}

/// The host of a run without a quest system: every call names an unknown form.
pub struct NoQuests;

fn unknown<T>(form: &HostIdentity) -> QuestResult<T> {
    Err(QuestHostError::UnknownForm(form.key.clone()))
}

impl InventoryHost for NoQuests {}

impl QuestHost for NoQuests {
    fn quest_start(&mut self, quest: &HostIdentity, _: &dyn VariableReader) -> QuestResult<()> {
        unknown(quest)
    }
    fn quest_stop(&mut self, quest: &HostIdentity, _: &dyn VariableReader) -> QuestResult<()> {
        unknown(quest)
    }
    fn quest_reset(&mut self, quest: &HostIdentity, _: &dyn VariableReader) -> QuestResult<()> {
        unknown(quest)
    }
    fn quest_is_running(&self, quest: &HostIdentity) -> QuestResult<bool> {
        unknown(quest)
    }
    fn quest_is_starting(&self, quest: &HostIdentity) -> QuestResult<bool> {
        unknown(quest)
    }
    fn quest_is_stopping(&self, quest: &HostIdentity) -> QuestResult<bool> {
        unknown(quest)
    }
    fn quest_is_stopped(&self, quest: &HostIdentity) -> QuestResult<bool> {
        unknown(quest)
    }
    fn quest_is_active(&self, quest: &HostIdentity) -> QuestResult<bool> {
        unknown(quest)
    }
    fn quest_is_completed(&self, quest: &HostIdentity) -> QuestResult<bool> {
        unknown(quest)
    }
    fn quest_set_active(&mut self, quest: &HostIdentity, _: bool) -> QuestResult<()> {
        unknown(quest)
    }
    fn quest_complete_quest(
        &mut self,
        quest: &HostIdentity,
        _: &dyn VariableReader,
    ) -> QuestResult<()> {
        unknown(quest)
    }
    fn quest_current_stage_id(&self, quest: &HostIdentity) -> QuestResult<i32> {
        unknown(quest)
    }
    fn quest_is_stage_done(&self, quest: &HostIdentity, _: i32) -> QuestResult<bool> {
        unknown(quest)
    }
    fn quest_set_current_stage_id(
        &mut self,
        quest: &HostIdentity,
        _: i32,
        _: &dyn VariableReader,
    ) -> QuestResult<()> {
        unknown(quest)
    }
    fn quest_has_objective(&self, quest: &HostIdentity, _: i32) -> QuestResult<bool> {
        unknown(quest)
    }
    fn quest_is_objective_displayed(&self, quest: &HostIdentity, _: i32) -> QuestResult<bool> {
        unknown(quest)
    }
    fn quest_is_objective_completed(&self, quest: &HostIdentity, _: i32) -> QuestResult<bool> {
        unknown(quest)
    }
    fn quest_is_objective_failed(&self, quest: &HostIdentity, _: i32) -> QuestResult<bool> {
        unknown(quest)
    }
    fn quest_set_objective_displayed(
        &mut self,
        quest: &HostIdentity,
        _: i32,
        _: bool,
        _: bool,
    ) -> QuestResult<()> {
        unknown(quest)
    }
    fn quest_set_objective_completed(
        &mut self,
        quest: &HostIdentity,
        _: i32,
        _: bool,
    ) -> QuestResult<()> {
        unknown(quest)
    }
    fn quest_set_objective_failed(
        &mut self,
        quest: &HostIdentity,
        _: i32,
        _: bool,
    ) -> QuestResult<()> {
        unknown(quest)
    }
    fn quest_complete_all_objectives(&mut self, quest: &HostIdentity) -> QuestResult<()> {
        unknown(quest)
    }
    fn quest_fail_all_objectives(&mut self, quest: &HostIdentity) -> QuestResult<()> {
        unknown(quest)
    }
    fn quest_alias(&self, quest: &HostIdentity, _: i32) -> QuestResult<HostForm> {
        unknown(quest)
    }
    fn quest_update_current_instance_global(
        &mut self,
        quest: &HostIdentity,
        _: &HostIdentity,
    ) -> QuestResult<bool> {
        unknown(quest)
    }
    fn alias_owning_quest(&self, alias: &HostIdentity) -> QuestResult<HostForm> {
        unknown(alias)
    }
    fn ref_alias_reference(&self, alias: &HostIdentity) -> QuestResult<Option<HostForm>> {
        unknown(alias)
    }
    fn ref_alias_force_ref_to(&mut self, alias: &HostIdentity, _: &HostForm) -> QuestResult<()> {
        unknown(alias)
    }
    fn ref_alias_clear(&mut self, alias: &HostIdentity) -> QuestResult<()> {
        unknown(alias)
    }
    fn ref_alias_apply_to_ref(
        &mut self,
        alias: &HostIdentity,
        _: &HostIdentity,
    ) -> QuestResult<()> {
        unknown(alias)
    }
    fn ref_alias_remove_from_ref(
        &mut self,
        alias: &HostIdentity,
        _: &HostIdentity,
    ) -> QuestResult<()> {
        unknown(alias)
    }
    fn location_alias_location(&self, alias: &HostIdentity) -> QuestResult<Option<HostForm>> {
        unknown(alias)
    }
    fn location_alias_force_location_to(
        &mut self,
        alias: &HostIdentity,
        _: &HostIdentity,
    ) -> QuestResult<()> {
        unknown(alias)
    }
    fn location_alias_clear(&mut self, alias: &HostIdentity) -> QuestResult<()> {
        unknown(alias)
    }
    fn collection_count(&self, alias: &HostIdentity) -> QuestResult<i32> {
        unknown(alias)
    }
    fn collection_get_at(&self, alias: &HostIdentity, _: i32) -> QuestResult<HostForm> {
        unknown(alias)
    }
    fn collection_find(&self, alias: &HostIdentity, _: &HostIdentity) -> QuestResult<Option<i32>> {
        unknown(alias)
    }
    fn collection_add_ref(&mut self, alias: &HostIdentity, _: &HostForm) -> QuestResult<()> {
        unknown(alias)
    }
    fn collection_remove_ref(&mut self, alias: &HostIdentity, _: &HostIdentity) -> QuestResult<()> {
        unknown(alias)
    }
    fn collection_remove_all(&mut self, alias: &HostIdentity) -> QuestResult<()> {
        unknown(alias)
    }
    fn has_direct_los(&self, _: &HostIdentity, _: &HostIdentity) -> bool {
        false
    }
    fn global_value(&self, global: &HostIdentity) -> QuestResult<f32> {
        unknown(global)
    }
    fn set_global_value(&mut self, global: &HostIdentity, _: f32) -> QuestResult<()> {
        unknown(global)
    }
}
