//! Fixtures for the virtual machine tests: an in-memory script source with the native type
//! scripts, a fake host, and a harness that attaches, runs and observes.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::random::RandomSource;
use crate::random::test_support::ScriptedRandom;

use super::effects::{
    HostForm, HostIdentity, HostInventoryError, HostView, InventoryHost, InventoryResult,
    QuestHost, QuestHostError, QuestResult, ScriptEffect, SitState, SoundHost, SoundRequest,
    StartedSound, VariableReader,
};
use super::name::Name;
use super::natives::{NativeEntry, NativeTable};
use super::opcode::Opcode;
use super::pex::Value as PexValue;
use super::properties::PropertyInput;
use super::scheduler::InstructionBudget;
use super::test_pex::{FunctionBuilder, ObjectBuilder, float, func, id, int, script};
use super::value::Value;
use super::vm::ScriptVm;

/// The key of the form a test attaches its script to.
pub const REF: &str = "ref";

/// Far more than any test script needs, so a run ends only when every stack is blocked or done.
pub const AMPLE_BUDGET: u64 = 100_000;

/// Compiled scripts by name.
#[derive(Default, Clone)]
pub struct Scripts {
    files: HashMap<String, Vec<u8>>,
}

impl Scripts {
    /// The native type scripts, declared as the game's own `.pex` files declare them.
    pub fn with_base_types() -> Self {
        let mut scripts = Self::default();
        for builder in base_types() {
            scripts = scripts.add(builder);
        }
        scripts
    }

    pub fn add(mut self, builder: ObjectBuilder) -> Self {
        let file = builder.build();
        let name = file.objects[0].name.as_str().to_ascii_lowercase();
        self.files.insert(name, super::test_pex::write(&file).bytes);
        self
    }

    pub fn source(self) -> impl Fn(&str) -> Option<Vec<u8>> + Send + 'static {
        move |name: &str| self.files.get(&name.to_ascii_lowercase()).cloned()
    }
}

fn native(name: &str) -> FunctionBuilder {
    func(name).native()
}

/// `GotoState` as `ScriptObject` implements it in script: `OnEndState` in the old state, the
/// switch of the implicit `::State`, then `OnBeginState` in the new state.
fn goto_state() -> FunctionBuilder {
    func("GotoState")
        .param("asNewState", "String")
        .local("oldState", "String")
        .op(Opcode::Assign, [id("oldState"), id("::State")])
        .method(
            "OnEndState",
            id("self"),
            "::nonevar",
            vec![id("asNewState")],
        )
        .op(Opcode::Assign, [id("::State"), id("asNewState")])
        .method(
            "OnBeginState",
            id("self"),
            "::nonevar",
            vec![id("oldState")],
        )
}

/// `IsEnabled` as `ObjectReference` implements it in script: `return !IsDisabled()`.
fn is_enabled() -> FunctionBuilder {
    func("IsEnabled")
        .returns("Bool")
        .local("disabled", "Bool")
        .method("IsDisabled", id("self"), "disabled", vec![])
        .op(Opcode::Not, [id("disabled"), id("disabled")])
        .ret(id("disabled"))
}

fn base_types() -> Vec<ObjectBuilder> {
    vec![
        script("ScriptObject")
            .function(goto_state())
            .function(func("GetState").returns("String").ret(id("::State")))
            .function(func("OnBeginState").param("asOldState", "String"))
            .function(func("OnEndState").param("asNewState", "String"))
            .function(func("OnInit"))
            .function(
                native("StartTimer")
                    .param("afInterval", "Float")
                    .param("aiTimerID", "Int"),
            )
            .function(native("CancelTimer").param("aiTimerID", "Int"))
            .function(
                native("SendCustomEvent")
                    .param("asEvent", "String")
                    .param("akArgs", "Var[]"),
            )
            .function(
                native("RegisterForCustomEvent")
                    .param("akSender", "ScriptObject")
                    .param("asEventName", "String"),
            )
            .function(
                native("UnregisterForCustomEvent")
                    .param("akSender", "ScriptObject")
                    .param("asEventName", "String"),
            )
            .function(native("UnregisterForAllCustomEvents"))
            .function(
                native("RegisterForRemoteEvent")
                    .returns("Bool")
                    .param("akEventSource", "ScriptObject")
                    .param("asEventName", "String"),
            )
            .function(
                native("UnregisterForRemoteEvent")
                    .param("akEventSource", "ScriptObject")
                    .param("asEventName", "String"),
            )
            .function(native("UnregisterForAllRemoteEvents"))
            .function(
                native("RegisterForAnimationEvent")
                    .returns("Bool")
                    .param("akSender", "ObjectReference")
                    .param("asEventName", "String"),
            )
            .function(
                native("UnregisterForAnimationEvent")
                    .param("akSender", "ObjectReference")
                    .param("asEventName", "String"),
            )
            .function(native("UnregisterForAllEvents"))
            .function(
                native("CallFunction")
                    .returns("Var")
                    .param("asFuncName", "String")
                    .param("aParams", "Var[]"),
            )
            .function(
                native("CallFunctionNoWait")
                    .param("asFuncName", "String")
                    .param("aParams", "Var[]"),
            ),
        script("Form").parent("ScriptObject"),
        script("Keyword").parent("Form"),
        script("ObjectReference")
            .parent("Form")
            .function(
                native("MoveTo")
                    .param("akTarget", "ObjectReference")
                    .param("afXOffset", "Float")
                    .param("afYOffset", "Float")
                    .param("afZOffset", "Float")
                    .param("abMatchRotation", "Bool"),
            )
            .function(
                native("Activate")
                    .returns("Bool")
                    .param("akActivator", "ObjectReference")
                    .param("abDefaultProcessingOnly", "Bool"),
            )
            .function(
                native("PlayAnimation")
                    .returns("Bool")
                    .param("asAnimation", "String"),
            )
            .function(
                native("PlayAnimationAndWait")
                    .returns("Bool")
                    .param("asAnimation", "String")
                    .param("asEventName", "String"),
            )
            .function(
                native("HasDirectLOS")
                    .returns("Bool")
                    .param("akTarget", "ObjectReference")
                    .param("asSourceNode", "String")
                    .param("asTargetNode", "String"),
            )
            .function(native("Enable").param("abFadeIn", "Bool"))
            .function(native("Disable").param("abFadeOut", "Bool"))
            .function(native("EnableNoWait").param("abFadeIn", "Bool"))
            .function(native("DisableNoWait").param("abFadeOut", "Bool"))
            .function(is_enabled())
            .function(native("IsDisabled").returns("Bool"))
            .function(
                native("GetLinkedRef")
                    .returns("ObjectReference")
                    .param("apKeyword", "Keyword"),
            )
            .function(
                native("BlockActivation")
                    .param("abBlocked", "Bool")
                    .param("abHideActivateText", "Bool"),
            )
            .function(native("GetBaseObject").returns("Form"))
            .function(native("Is3DLoaded").returns("Bool"))
            .function(native("SetDestroyed").param("abDestroyed", "Bool"))
            .function(native("IsDestroyed").returns("Bool"))
            .function(
                native("IsFurnitureInUse")
                    .returns("Bool")
                    .param("abIgnoreReserved", "Bool"),
            )
            .function(native("SetOpen").param("abOpen", "Bool"))
            .function(native("GetCurrentLocation").returns("Location"))
            .function(
                native("AddItem")
                    .param("akItemToAdd", "Form")
                    .param("aiCount", "Int")
                    .param("abSilent", "Bool"),
            )
            .function(
                native("RemoveItem")
                    .param("akItemToRemove", "Form")
                    .param("aiCount", "Int")
                    .param("abSilent", "Bool")
                    .param("akOtherContainer", "ObjectReference"),
            )
            .function(
                native("RemoveAllItems")
                    .param("akTransferTo", "ObjectReference")
                    .param("abKeepOwnership", "Bool"),
            ),
        script("Actor")
            .parent("ObjectReference")
            .function(
                native("EquipItem")
                    .param("akItem", "Form")
                    .param("abPreventRemoval", "Bool")
                    .param("abSilent", "Bool"),
            )
            .function(
                native("UnequipItem")
                    .param("akItem", "Form")
                    .param("abPreventEquip", "Bool")
                    .param("abSilent", "Bool"),
            )
            .function(native("IsInCombat").returns("Bool"))
            .function(native("GetSitState").returns("Int")),
        script("Debug")
            .function(native("Notification").global().param("asText", "String"))
            .function(
                native("Trace")
                    .global()
                    .param("asTextToPrint", "String")
                    .param("aiSeverity", "Int"),
            )
            .function(native("MessageBox").global().param("asText", "String")),
        script("Utility")
            .function(native("Wait").global().param("afSeconds", "Float"))
            .function(
                native("RandomInt")
                    .global()
                    .returns("Int")
                    .param("aiMin", "Int")
                    .param("aiMax", "Int"),
            )
            .function(
                native("RandomFloat")
                    .global()
                    .returns("Float")
                    .param("afMin", "Float")
                    .param("afMax", "Float"),
            )
            .function(native("GetCurrentRealTime").global().returns("Float"))
            .function(
                native("CallGlobalFunction")
                    .global()
                    .returns("Var")
                    .param("asScriptName", "String")
                    .param("asFuncName", "String")
                    .param("aParams", "Var[]"),
            )
            .function(
                native("CallGlobalFunctionNoWait")
                    .global()
                    .param("asScriptName", "String")
                    .param("asFuncName", "String")
                    .param("aParams", "Var[]"),
            ),
        script("Game")
            .function(native("GetPlayer").global().returns("Actor"))
            .function(native("ForceFirstPerson").global())
            .function(
                native("FadeOutGame")
                    .global()
                    .param("abFadingOut", "Bool")
                    .param("abBlackFade", "Bool")
                    .param("afSecsBeforeFade", "Float")
                    .param("afFadeDuration", "Float")
                    .param("abStayFaded", "Bool"),
            ),
        script("Weather")
            .parent("Form")
            .function(native("ForceActive").param("abOverride", "Bool")),
        input_enable_layer_type(),
        script("Sound")
            .parent("Form")
            .function(
                native("Play")
                    .returns("Int")
                    .param("akSource", "ObjectReference"),
            )
            .function(
                native("PlayAndWait")
                    .returns("Bool")
                    .param("akSource", "ObjectReference"),
            )
            .function(
                native("StopInstance")
                    .global()
                    .param("aiPlaybackInstanceID", "Int"),
            )
            .function(
                native("SetInstanceVolume")
                    .global()
                    .param("aiPlaybackInstanceID", "Int")
                    .param("afVolume", "Float"),
            ),
        script("Location").parent("Form"),
        script("GlobalVariable")
            .parent("Form")
            .function(native("SetValue").param("afNewValue", "Float"))
            .function(native("GetValue").returns("Float")),
        quest_type(),
        script("Alias")
            .parent("ScriptObject")
            .function(native("GetOwningQuest").returns("Quest"))
            .function(native("StopObjectProfiling"))
            .function(native("StartObjectProfiling")),
        script("ReferenceAlias")
            .parent("Alias")
            .function(native("ApplyToRef").param("akRef", "ObjectReference"))
            .function(native("GetReference").returns("ObjectReference"))
            .function(native("Clear"))
            .function(native("RemoveFromRef").param("akRef", "ObjectReference"))
            .function(native("ForceRefTo").param("akNewRef", "ObjectReference")),
        script("RefCollectionAlias")
            .parent("Alias")
            .function(native("RemoveAll"))
            .function(
                native("Find")
                    .returns("Int")
                    .param("akFindRef", "ObjectReference"),
            )
            .function(native("RemoveRef").param("akRemoveRef", "ObjectReference"))
            .function(native("addRef").param("akNewRef", "ObjectReference"))
            .function(
                native("GetAt")
                    .returns("ObjectReference")
                    .param("aiIndex", "Int"),
            )
            .function(native("GetCount").returns("Int")),
        script("LocationAlias")
            .parent("Alias")
            .function(native("ForceLocationTo").param("akNewLocation", "Location"))
            .function(native("GetLocation").returns("Location"))
            .function(native("Clear")),
    ]
}

/// The parameters of `DisablePlayerControls` and `EnablePlayerControls`, as the `.pex` names them.
const PLAYER_CONTROLS_PARAMETERS: [&str; 11] = [
    "abMovement",
    "abFighting",
    "abCamSwitch",
    "abLooking",
    "abSneaking",
    "abMenu",
    "abActivate",
    "abJournalTabs",
    "abVATS",
    "abFavorites",
    "abRunning",
];

/// The single controls of `InputEnableLayer`, as `Enable<name>` and `Is<name>Enabled`.
const SINGLE_CONTROLS: [&str; 15] = [
    "Activate",
    "VATS",
    "CamSwitch",
    "FastTravel",
    "Favorites",
    "Fighting",
    "Journal",
    "Jumping",
    "Looking",
    "Menu",
    "Movement",
    "Running",
    "Sprinting",
    "ZKey",
    "Sneaking",
];

/// `InputEnableLayer` with the natives its `.pex` declares.
fn input_enable_layer_type() -> ObjectBuilder {
    let player_controls = |name: &str| {
        PLAYER_CONTROLS_PARAMETERS
            .into_iter()
            .fold(native(name), |function, parameter| {
                function.param(parameter, "Bool")
            })
    };
    let mut layer = script("InputEnableLayer")
        .parent("ScriptObject")
        .function(native("Create").global().returns("InputEnableLayer"))
        .function(native("Delete"))
        .function(native("Reset"))
        .function(player_controls("DisablePlayerControls"))
        .function(player_controls("EnablePlayerControls"));
    for control in SINGLE_CONTROLS {
        layer = layer
            .function(native(&format!("Enable{control}")).param("abEnable", "Bool"))
            .function(native(&format!("Is{control}Enabled")).returns("Bool"));
    }
    layer
}

/// `Quest` with the natives its `.pex` declares.
fn quest_type() -> ObjectBuilder {
    let objective = |name: &str| native(name).returns("Bool").param("aiObjective", "Int");
    script("Quest")
        .parent("Form")
        .function(native("IsCompleted").returns("Bool"))
        .function(native("IsRunning").returns("Bool"))
        .function(native("SetActive").param("abActive", "Bool"))
        .function(native("Stop"))
        .function(native("FailAllObjectives"))
        .function(native("ResetSpeechChallenges"))
        .function(objective("IsObjectiveFailed"))
        .function(objective("IsObjectiveCompleted"))
        .function(
            native("UpdateCurrentInstanceGlobal")
                .returns("Bool")
                .param("aUpdateGlobal", "GlobalVariable"),
        )
        .function(native("IsStarting").returns("Bool"))
        .function(
            native("GetAlias")
                .returns("Alias")
                .param("aiAliasID", "Int"),
        )
        .function(native("IsActive").returns("Bool"))
        .function(
            native("IsStageDone")
                .returns("Bool")
                .param("aiStage", "Int"),
        )
        .function(native("GetCurrentStageID").returns("Int"))
        .function(
            native("SetObjectiveDisplayed")
                .param("aiObjective", "Int")
                .param("abDisplayed", "Bool")
                .param("abForce", "Bool"),
        )
        .function(native("CompleteQuest"))
        .function(
            native("SetCurrentStageID")
                .returns("Bool")
                .param("aiStageID", "Int"),
        )
        .function(
            native("SetObjectiveFailed")
                .param("aiObjective", "Int")
                .param("abFailed", "Bool"),
        )
        .function(
            native("SetObjectiveCompleted")
                .param("aiObjective", "Int")
                .param("abCompleted", "Bool"),
        )
        .function(native("CompleteAllObjectives"))
        .function(native("IsStopping").returns("Bool"))
        .function(native("Start").returns("Bool"))
        .function(objective("IsObjectiveDisplayed"))
        .function(objective("HasObjective"))
        .function(native("IsStopped").returns("Bool"))
        .function(native("Reset"))
}

/// Builders for the instruction patterns the compiler emits for calls and traces.
pub trait FunctionExt {
    /// `Debug.Trace(value as String, 0)`.
    fn trace(self, value: PexValue) -> Self;
    /// `dest = object.name(args)`.
    fn method(self, name: &str, object: PexValue, dest: &str, args: Vec<PexValue>) -> Self;
    /// `dest = Script.name(args)`.
    fn global_call(self, script: &str, name: &str, dest: &str, args: Vec<PexValue>) -> Self;
}

impl FunctionExt for FunctionBuilder {
    fn trace(self, value: PexValue) -> Self {
        self.ensure_local("::trace", "String")
            .op(Opcode::Cast, [id("::trace"), value])
            .global_call("Debug", "Trace", "::nonevar", vec![id("::trace"), int(0)])
    }

    fn method(self, name: &str, object: PexValue, dest: &str, args: Vec<PexValue>) -> Self {
        self.call(Opcode::CallMethod, [id(name), object, id(dest)], args)
    }

    fn global_call(self, script: &str, name: &str, dest: &str, args: Vec<PexValue>) -> Self {
        self.call(Opcode::CallStatic, [id(script), id(name), id(dest)], args)
    }
}

/// `f` followed by `Utility.Wait(seconds)`.
pub fn wait(f: FunctionBuilder, seconds: f32) -> FunctionBuilder {
    f.global_call("Utility", "Wait", "::nonevar", vec![float(seconds)])
}

pub fn identity(key: &str) -> HostIdentity {
    HostIdentity {
        host_id: None,
        key: key.to_owned(),
    }
}

pub fn host_form(key: &str, native_type: &str) -> HostForm {
    HostForm {
        identity: identity(key),
        native_type: native_type.to_owned(),
    }
}

/// A host whose answers the test sets.
#[derive(Default)]
pub struct FakeHost {
    pub player: Option<HostForm>,
    pub disabled: HashSet<String>,
    pub loaded: HashSet<String>,
    pub in_combat: HashSet<String>,
    /// By actor key; an actor not listed is not sitting.
    pub sit_states: HashMap<String, SitState>,
    pub furniture_in_use: HashSet<String>,
    pub destroyed: HashSet<String>,
    /// By (form key, keyword key).
    pub linked: HashMap<(String, Option<String>), HostForm>,
    /// By reference key.
    pub bases: HashMap<String, HostForm>,
}

impl HostView for FakeHost {
    fn player(&self) -> Option<HostForm> {
        self.player.clone()
    }

    fn is_enabled(&self, form: &HostIdentity) -> bool {
        !self.disabled.contains(&form.key)
    }

    fn linked_ref(&self, form: &HostIdentity, keyword: Option<&HostIdentity>) -> Option<HostForm> {
        let key = (form.key.clone(), keyword.map(|k| k.key.clone()));
        self.linked.get(&key).cloned()
    }

    fn is_3d_loaded(&self, form: &HostIdentity) -> bool {
        self.loaded.contains(&form.key)
    }

    fn is_in_combat(&self, form: &HostIdentity) -> bool {
        self.in_combat.contains(&form.key)
    }

    fn is_destroyed(&self, form: &HostIdentity) -> bool {
        self.destroyed.contains(&form.key)
    }

    fn sit_state(&self, form: &HostIdentity) -> SitState {
        self.sit_states
            .get(&form.key)
            .copied()
            .unwrap_or(SitState::NotSitting)
    }

    fn is_furniture_in_use(&self, form: &HostIdentity) -> bool {
        self.furniture_in_use.contains(&form.key)
    }

    fn base_object(&self, form: &HostIdentity) -> Option<HostForm> {
        self.bases.get(&form.key).cloned()
    }
}

/// What a fake alias holds.
#[derive(Debug, Clone, PartialEq)]
pub enum FakeContent {
    Reference(Option<HostForm>),
    Location(Option<HostForm>),
    Collection(Vec<HostForm>),
}

impl FakeContent {
    fn native_type(&self) -> &'static str {
        match self {
            Self::Reference(_) => "ReferenceAlias",
            Self::Location(_) => "LocationAlias",
            Self::Collection(_) => "RefCollectionAlias",
        }
    }
}

/// One objective of a fake quest: displayed, completed, failed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FakeObjective {
    pub displayed: bool,
    pub completed: bool,
    pub failed: bool,
}

#[derive(Debug, Default)]
pub struct FakeQuest {
    pub running: bool,
    pub active: bool,
    pub completed: bool,
    pub stage: i32,
    pub stages_done: HashSet<i32>,
    pub objectives: BTreeMap<i32, FakeObjective>,
    /// Alias keys by alias id.
    pub aliases: BTreeMap<i32, String>,
}

/// A sound host that records what scripts ask of it. It starts every sound except those in
/// `refused`, numbering the instances 1, 2, 3 and so on.
#[derive(Default)]
pub struct FakeSounds {
    /// The keys of the sounds that cannot start.
    pub refused: HashSet<String>,
    /// How long a sound plays, by key; a sound not listed plays for a second, `None` loops.
    pub lengths: HashMap<String, Option<f32>>,
    /// What started: script, sound key, source key, instance id.
    pub played: Vec<(String, String, Option<String>, i32)>,
    pub stopped: Vec<i32>,
    pub volumes: Vec<(i32, f32)>,
}

impl SoundHost for FakeSounds {
    fn play(&mut self, request: &SoundRequest<'_>) -> Option<StartedSound> {
        if self.refused.contains(&request.sound.key) {
            return None;
        }
        let id = i32::try_from(self.played.len() + 1).expect("few sounds");
        self.played.push((
            request.script.to_owned(),
            request.sound.key.clone(),
            request.source.map(|source| source.key.clone()),
            id,
        ));
        let seconds = self
            .lengths
            .get(&request.sound.key)
            .copied()
            .unwrap_or(Some(1.0));
        Some(StartedSound { id, seconds })
    }

    fn stop(&mut self, id: i32) {
        self.stopped.push(id);
    }

    fn set_volume(&mut self, id: i32, volume: f32) {
        self.volumes.push((id, volume));
    }
}

/// An in-memory quest system: quests, their stages and objectives, aliases and globals.
#[derive(Default)]
pub struct FakeQuests {
    pub quests: HashMap<String, FakeQuest>,
    /// By alias key, `"<quest>#alias<id>"`, with the quest that owns it.
    pub aliases: HashMap<String, (String, FakeContent)>,
    pub globals: HashMap<String, f32>,
    /// Quests whose `Start` is refused.
    pub unstartable: HashSet<String>,
    /// The `(source, target)` pairs that see each other.
    pub sight: HashSet<(String, String)>,
    /// The known scenes, with whether each plays.
    pub scenes: HashMap<String, bool>,
    /// What the natives asked of the player's inventory, in order.
    pub inventory_calls: Vec<InventoryCall>,
    /// The refusal the inventory answers every call with, when set.
    pub inventory_refusal: Option<HostInventoryError>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InventoryCall {
    Add { item: String, count: u32 },
    Remove { item: String, count: u32 },
    Equip(String),
    Unequip(String),
}

impl FakeQuests {
    fn record(&mut self, call: InventoryCall) -> InventoryResult<()> {
        self.inventory_calls.push(call);
        self.inventory_refusal.clone().map_or(Ok(()), Err)
    }
}

impl InventoryHost for FakeQuests {
    fn add_player_item(&mut self, item: &HostIdentity, count: u32) -> InventoryResult<()> {
        self.record(InventoryCall::Add {
            item: item.key.clone(),
            count,
        })
    }

    fn remove_player_item(&mut self, item: &HostIdentity, count: u32) -> InventoryResult<()> {
        self.record(InventoryCall::Remove {
            item: item.key.clone(),
            count,
        })
    }

    fn equip_player_item(&mut self, item: &HostIdentity) -> InventoryResult<()> {
        self.record(InventoryCall::Equip(item.key.clone()))
    }

    fn unequip_player_item(&mut self, item: &HostIdentity) -> InventoryResult<()> {
        self.record(InventoryCall::Unequip(item.key.clone()))
    }
}

impl FakeQuests {
    pub fn add_quest(&mut self, key: &str) -> &mut FakeQuest {
        self.quests.entry(key.to_owned()).or_default()
    }

    /// Adds the alias `id` of `quest`, and returns the alias key.
    pub fn add_alias(&mut self, quest: &str, id: i32, content: FakeContent) -> String {
        let key = format!("{quest}#alias{id}");
        self.add_quest(quest).aliases.insert(id, key.clone());
        self.aliases
            .insert(key.clone(), (quest.to_owned(), content));
        key
    }

    fn quest(&self, quest: &HostIdentity) -> QuestResult<&FakeQuest> {
        self.quests
            .get(&quest.key)
            .ok_or_else(|| QuestHostError::UnknownForm(quest.key.clone()))
    }

    fn quest_mut(&mut self, quest: &HostIdentity) -> QuestResult<&mut FakeQuest> {
        self.quests
            .get_mut(&quest.key)
            .ok_or_else(|| QuestHostError::UnknownForm(quest.key.clone()))
    }

    fn content(&self, alias: &HostIdentity) -> QuestResult<&FakeContent> {
        self.aliases
            .get(&alias.key)
            .map(|(_, content)| content)
            .ok_or_else(|| QuestHostError::UnknownForm(alias.key.clone()))
    }

    fn content_mut(&mut self, alias: &HostIdentity) -> QuestResult<&mut FakeContent> {
        self.aliases
            .get_mut(&alias.key)
            .map(|(_, content)| content)
            .ok_or_else(|| QuestHostError::UnknownForm(alias.key.clone()))
    }

    fn objective(&self, quest: &HostIdentity, objective: i32) -> QuestResult<FakeObjective> {
        Ok(self
            .quest(quest)?
            .objectives
            .get(&objective)
            .copied()
            .unwrap_or_default())
    }

    fn objective_mut(
        &mut self,
        quest: &HostIdentity,
        objective: i32,
    ) -> QuestResult<&mut FakeObjective> {
        self.quest_mut(quest)?
            .objectives
            .get_mut(&objective)
            .ok_or_else(|| {
                QuestHostError::Refused(format!("{} has no objective {objective}", quest.key))
            })
    }
}

fn wrong_kind<T>(alias: &HostIdentity) -> QuestResult<T> {
    Err(QuestHostError::Refused(format!(
        "{} is not an alias of that kind",
        alias.key
    )))
}

impl QuestHost for FakeQuests {
    fn quest_start(&mut self, quest: &HostIdentity, _: &dyn VariableReader) -> QuestResult<()> {
        if self.unstartable.contains(&quest.key) {
            return Err(QuestHostError::Refused(format!(
                "{} cannot start",
                quest.key
            )));
        }
        self.quest_mut(quest)?.running = true;
        Ok(())
    }

    fn quest_stop(&mut self, quest: &HostIdentity, _: &dyn VariableReader) -> QuestResult<()> {
        self.quest_mut(quest)?.running = false;
        Ok(())
    }

    fn quest_reset(&mut self, quest: &HostIdentity, _: &dyn VariableReader) -> QuestResult<()> {
        let quest = self.quest_mut(quest)?;
        quest.running = false;
        quest.completed = false;
        quest.stage = 0;
        quest.stages_done.clear();
        quest
            .objectives
            .values_mut()
            .for_each(|o| *o = FakeObjective::default());
        Ok(())
    }

    fn quest_is_running(&self, quest: &HostIdentity) -> QuestResult<bool> {
        Ok(self.quest(quest)?.running)
    }

    fn quest_is_starting(&self, quest: &HostIdentity) -> QuestResult<bool> {
        self.quest(quest).map(|_| false)
    }

    fn quest_is_stopping(&self, quest: &HostIdentity) -> QuestResult<bool> {
        self.quest(quest).map(|_| false)
    }

    fn quest_is_stopped(&self, quest: &HostIdentity) -> QuestResult<bool> {
        Ok(!self.quest(quest)?.running)
    }

    fn quest_is_active(&self, quest: &HostIdentity) -> QuestResult<bool> {
        Ok(self.quest(quest)?.active)
    }

    fn quest_is_completed(&self, quest: &HostIdentity) -> QuestResult<bool> {
        Ok(self.quest(quest)?.completed)
    }

    fn quest_set_active(&mut self, quest: &HostIdentity, active: bool) -> QuestResult<()> {
        self.quest_mut(quest)?.active = active;
        Ok(())
    }

    fn quest_complete_quest(
        &mut self,
        quest: &HostIdentity,
        _: &dyn VariableReader,
    ) -> QuestResult<()> {
        self.quest_mut(quest)?.completed = true;
        Ok(())
    }

    fn quest_current_stage_id(&self, quest: &HostIdentity) -> QuestResult<i32> {
        Ok(self.quest(quest)?.stage)
    }

    fn quest_is_stage_done(&self, quest: &HostIdentity, stage: i32) -> QuestResult<bool> {
        Ok(self.quest(quest)?.stages_done.contains(&stage))
    }

    fn quest_set_current_stage_id(
        &mut self,
        quest: &HostIdentity,
        stage: i32,
        _: &dyn VariableReader,
    ) -> QuestResult<()> {
        let quest = self.quest_mut(quest)?;
        quest.stage = stage;
        quest.stages_done.insert(stage);
        Ok(())
    }

    fn quest_has_objective(&self, quest: &HostIdentity, objective: i32) -> QuestResult<bool> {
        Ok(self.quest(quest)?.objectives.contains_key(&objective))
    }

    fn quest_is_objective_displayed(
        &self,
        quest: &HostIdentity,
        objective: i32,
    ) -> QuestResult<bool> {
        Ok(self.objective(quest, objective)?.displayed)
    }

    fn quest_is_objective_completed(
        &self,
        quest: &HostIdentity,
        objective: i32,
    ) -> QuestResult<bool> {
        Ok(self.objective(quest, objective)?.completed)
    }

    fn quest_is_objective_failed(&self, quest: &HostIdentity, objective: i32) -> QuestResult<bool> {
        Ok(self.objective(quest, objective)?.failed)
    }

    fn quest_set_objective_displayed(
        &mut self,
        quest: &HostIdentity,
        objective: i32,
        displayed: bool,
        _: bool,
    ) -> QuestResult<()> {
        self.objective_mut(quest, objective)?.displayed = displayed;
        Ok(())
    }

    fn quest_set_objective_completed(
        &mut self,
        quest: &HostIdentity,
        objective: i32,
        completed: bool,
    ) -> QuestResult<()> {
        self.objective_mut(quest, objective)?.completed = completed;
        Ok(())
    }

    fn quest_set_objective_failed(
        &mut self,
        quest: &HostIdentity,
        objective: i32,
        failed: bool,
    ) -> QuestResult<()> {
        self.objective_mut(quest, objective)?.failed = failed;
        Ok(())
    }

    fn quest_complete_all_objectives(&mut self, quest: &HostIdentity) -> QuestResult<()> {
        for objective in self.quest_mut(quest)?.objectives.values_mut() {
            objective.completed = true;
        }
        Ok(())
    }

    fn quest_fail_all_objectives(&mut self, quest: &HostIdentity) -> QuestResult<()> {
        for objective in self.quest_mut(quest)?.objectives.values_mut() {
            objective.failed = true;
        }
        Ok(())
    }

    fn quest_alias(&self, quest: &HostIdentity, alias_id: i32) -> QuestResult<HostForm> {
        let key = self.quest(quest)?.aliases.get(&alias_id).ok_or_else(|| {
            QuestHostError::Refused(format!("{} has no alias {alias_id}", quest.key))
        })?;
        Ok(host_form(key, self.aliases[key].1.native_type()))
    }

    fn quest_update_current_instance_global(
        &mut self,
        quest: &HostIdentity,
        global: &HostIdentity,
    ) -> QuestResult<bool> {
        self.quest(quest)?;
        Ok(self.globals.contains_key(&global.key))
    }

    fn alias_owning_quest(&self, alias: &HostIdentity) -> QuestResult<HostForm> {
        self.aliases
            .get(&alias.key)
            .map(|(quest, _)| host_form(quest, "Quest"))
            .ok_or_else(|| QuestHostError::UnknownForm(alias.key.clone()))
    }

    fn ref_alias_reference(&self, alias: &HostIdentity) -> QuestResult<Option<HostForm>> {
        match self.content(alias)? {
            FakeContent::Reference(held) => Ok(held.clone()),
            _ => wrong_kind(alias),
        }
    }

    fn ref_alias_force_ref_to(
        &mut self,
        alias: &HostIdentity,
        reference: &HostForm,
    ) -> QuestResult<()> {
        match self.content_mut(alias)? {
            FakeContent::Reference(held) => {
                *held = Some(reference.clone());
                Ok(())
            }
            _ => wrong_kind(alias),
        }
    }

    fn ref_alias_clear(&mut self, alias: &HostIdentity) -> QuestResult<()> {
        match self.content_mut(alias)? {
            FakeContent::Reference(held) => {
                *held = None;
                Ok(())
            }
            _ => wrong_kind(alias),
        }
    }

    fn ref_alias_apply_to_ref(
        &mut self,
        alias: &HostIdentity,
        _: &HostIdentity,
    ) -> QuestResult<()> {
        self.content(alias).map(|_| ())
    }

    fn ref_alias_remove_from_ref(
        &mut self,
        alias: &HostIdentity,
        _: &HostIdentity,
    ) -> QuestResult<()> {
        self.content(alias).map(|_| ())
    }

    fn location_alias_location(&self, alias: &HostIdentity) -> QuestResult<Option<HostForm>> {
        match self.content(alias)? {
            FakeContent::Location(held) => Ok(held.clone()),
            _ => wrong_kind(alias),
        }
    }

    fn location_alias_force_location_to(
        &mut self,
        alias: &HostIdentity,
        location: &HostIdentity,
    ) -> QuestResult<()> {
        match self.content_mut(alias)? {
            FakeContent::Location(held) => {
                *held = Some(host_form(&location.key, "Location"));
                Ok(())
            }
            _ => wrong_kind(alias),
        }
    }

    fn location_alias_clear(&mut self, alias: &HostIdentity) -> QuestResult<()> {
        match self.content_mut(alias)? {
            FakeContent::Location(held) => {
                *held = None;
                Ok(())
            }
            _ => wrong_kind(alias),
        }
    }

    fn collection_count(&self, alias: &HostIdentity) -> QuestResult<i32> {
        match self.content(alias)? {
            FakeContent::Collection(held) => Ok(i32::try_from(held.len()).unwrap_or(i32::MAX)),
            _ => wrong_kind(alias),
        }
    }

    fn collection_get_at(&self, alias: &HostIdentity, index: i32) -> QuestResult<HostForm> {
        match self.content(alias)? {
            FakeContent::Collection(held) => usize::try_from(index)
                .ok()
                .and_then(|index| held.get(index))
                .cloned()
                .ok_or_else(|| {
                    QuestHostError::Refused(format!("{} has no index {index}", alias.key))
                }),
            _ => wrong_kind(alias),
        }
    }

    fn collection_find(
        &self,
        alias: &HostIdentity,
        reference: &HostIdentity,
    ) -> QuestResult<Option<i32>> {
        match self.content(alias)? {
            FakeContent::Collection(held) => Ok(held
                .iter()
                .position(|form| form.identity.key == reference.key)
                .and_then(|index| i32::try_from(index).ok())),
            _ => wrong_kind(alias),
        }
    }

    fn collection_add_ref(
        &mut self,
        alias: &HostIdentity,
        reference: &HostForm,
    ) -> QuestResult<()> {
        match self.content_mut(alias)? {
            FakeContent::Collection(held) => {
                held.push(reference.clone());
                Ok(())
            }
            _ => wrong_kind(alias),
        }
    }

    fn collection_remove_ref(
        &mut self,
        alias: &HostIdentity,
        reference: &HostIdentity,
    ) -> QuestResult<()> {
        match self.content_mut(alias)? {
            FakeContent::Collection(held) => {
                held.retain(|form| form.identity.key != reference.key);
                Ok(())
            }
            _ => wrong_kind(alias),
        }
    }

    fn collection_remove_all(&mut self, alias: &HostIdentity) -> QuestResult<()> {
        match self.content_mut(alias)? {
            FakeContent::Collection(held) => {
                held.clear();
                Ok(())
            }
            _ => wrong_kind(alias),
        }
    }

    fn global_value(&self, global: &HostIdentity) -> QuestResult<f32> {
        self.globals
            .get(&global.key)
            .copied()
            .ok_or_else(|| QuestHostError::UnknownForm(global.key.clone()))
    }

    fn set_global_value(&mut self, global: &HostIdentity, value: f32) -> QuestResult<()> {
        let slot = self
            .globals
            .get_mut(&global.key)
            .ok_or_else(|| QuestHostError::UnknownForm(global.key.clone()))?;
        *slot = value;
        Ok(())
    }

    fn has_direct_los(&self, source: &HostIdentity, target: &HostIdentity) -> bool {
        self.sight
            .contains(&(source.key.clone(), target.key.clone()))
    }

    fn scene_start(&mut self, scene: &HostIdentity, _: &dyn VariableReader) -> QuestResult<()> {
        self.set_scene_playing(scene, true)
    }

    fn scene_stop(&mut self, scene: &HostIdentity) -> QuestResult<()> {
        self.set_scene_playing(scene, false)
    }

    fn scene_is_playing(&self, scene: &HostIdentity) -> QuestResult<bool> {
        self.scenes
            .get(&scene.key)
            .copied()
            .ok_or_else(|| QuestHostError::UnknownForm(scene.key.clone()))
    }
}

impl FakeQuests {
    fn set_scene_playing(&mut self, scene: &HostIdentity, playing: bool) -> QuestResult<()> {
        let state = self
            .scenes
            .get_mut(&scene.key)
            .ok_or_else(|| QuestHostError::UnknownForm(scene.key.clone()))?;
        *state = playing;
        Ok(())
    }
}

pub struct Harness {
    pub vm: ScriptVm,
    pub host: FakeHost,
    pub quests: FakeQuests,
    pub sounds: FakeSounds,
}

impl Harness {
    pub fn new(scripts: Scripts) -> Self {
        Self::with_random(scripts, ScriptedRandom::silent())
    }

    pub fn with_random(scripts: Scripts, random: impl RandomSource + 'static) -> Self {
        Self {
            vm: ScriptVm::new(scripts.source(), Box::new(random)),
            host: FakeHost::default(),
            quests: FakeQuests::default(),
            sounds: FakeSounds::default(),
        }
    }

    /// A harness whose natives include `extra`, for natives the standard table lacks.
    pub fn with_natives(scripts: Scripts, extra: &[NativeEntry]) -> Self {
        let mut natives = NativeTable::standard();
        natives.add(extra);
        Self {
            vm: ScriptVm::with_natives(
                scripts.source(),
                Box::new(ScriptedRandom::silent()),
                natives,
            ),
            host: FakeHost::default(),
            quests: FakeQuests::default(),
            sounds: FakeSounds::default(),
        }
    }

    /// Attaches `script` to the `ObjectReference` form `key`; panics when it cannot load.
    pub fn attach(&mut self, key: &str, script: &str) -> HostIdentity {
        self.attach_with(key, script, &[])
    }

    pub fn attach_with(
        &mut self,
        key: &str,
        script: &str,
        properties: &[PropertyInput],
    ) -> HostIdentity {
        let form = host_form(key, "ObjectReference");
        self.vm
            .attach(&form, script, properties)
            .unwrap_or_else(|error| panic!("{error}"));
        form.identity
    }

    pub fn post(&mut self, event: &str, key: &str, args: &[Value]) {
        self.vm.post_event(event, &identity(key), args);
    }

    /// Runs without advancing time until nothing is ready.
    pub fn run(&mut self) -> Vec<ScriptEffect> {
        self.run_for(0.0, AMPLE_BUDGET)
    }

    pub fn run_for(&mut self, dt: f32, instructions: u64) -> Vec<ScriptEffect> {
        self.vm.run_with_host(
            dt,
            &mut InstructionBudget::new(instructions),
            &self.host,
            &mut self.quests,
            &mut self.sounds,
        )
    }

    /// The value of the variable `name` of the instance of `script` on the form `key`.
    pub fn variable(&self, key: &str, script: &str, name: &str) -> Value {
        let machine = self.vm.machine();
        let world = &machine.world;
        let form = world.forms.find(&identity(key)).expect("a known form");
        let instance = world
            .forms
            .get(form)
            .attached
            .iter()
            .filter_map(|&id| world.instances.get(id))
            .find(|instance| instance.class.name == Name::new(script))
            .expect("an attached instance of the script");
        let name = Name::new(name);
        let slot = instance
            .class
            .variables
            .iter()
            .rposition(|variable| variable.name == name)
            .expect("a variable of that name");
        instance.variables[slot].clone()
    }
}

/// The texts of the trace effects, in order.
pub fn traces(effects: &[ScriptEffect]) -> Vec<String> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            ScriptEffect::Trace { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

/// A harness over the base types and `builders`.
pub fn harness(builders: impl IntoIterator<Item = ObjectBuilder>) -> Harness {
    let scripts = builders
        .into_iter()
        .fold(Scripts::with_base_types(), Scripts::add);
    Harness::new(scripts)
}

/// Attaches `builder` (named `name`) to the form [`REF`], runs until nothing is ready and returns
/// the harness with the traces of the run.
pub fn run_script(builder: ObjectBuilder, name: &str) -> (Harness, Vec<String>) {
    let mut harness = Harness::new(Scripts::with_base_types().add(builder));
    harness.attach(REF, name);
    let effects = harness.run();
    (harness, traces(&effects))
}
