//! Native functions: the functions a `.pex` file declares `native`, implemented here. One table
//! keyed by declaring script and function name, built from a static slice per file.

/// A `NATIVES` table from `"Script"."Function" => implementation` lines.
macro_rules! natives {
    ($($script:literal . $function:literal => $call:ident,)*) => {
        pub(super) const NATIVES: &[NativeEntry] = &[$(NativeEntry {
            script: $script,
            function: $function,
            call: $call,
        }),*];
    };
}

mod actor;
mod alias;
mod debug;
mod game;
mod global_variable;
mod input_enable_layer;
mod inventory;
mod math;
mod object_reference;
mod quest;
mod script_object;
mod sound;
mod utility;
mod weather;

mod game_perspective;
mod game_pipboy;
mod game_start;
mod message;
mod object_reference_doors;
mod object_reference_move;
mod scene;

use std::collections::HashMap;

use crate::random::RandomSource;

use super::class::FunctionDef;
use super::effects::{
    HostForm, HostIdentity, HostInventoryError, HostView, QuestHost, QuestHostError, QuestResult,
    ScriptEffect, SoundHost, VariableReader,
};
use super::events::Delivery;
use super::name::Name;
use super::object::{InstanceId, World};
use super::scheduler::LatentToken;
use super::value::{self, ObjectValue, Value};
use super::variables::WorldVariables;

pub(crate) type NativeFn = fn(&mut NativeCall<'_>) -> Result<NativeOutcome, NativeError>;

pub(crate) struct NativeEntry {
    pub script: &'static str,
    pub function: &'static str,
    pub call: NativeFn,
}

/// What a native call does to the calling stack.
pub(crate) enum NativeOutcome {
    Return(Value),
    /// A latent wait for game seconds, advanced by the `dt` of each run.
    Wait {
        seconds: f32,
    },
    /// A call of a script function by name, which the machine resolves (`CallFunction` and kin).
    Call(CallRequest),
    /// A latent wait until the host completes the token.
    Host(LatentToken),
}

/// A function named at run time, its arguments a `Var[]` (or None for none), and whether the
/// caller waits for its result.
pub(crate) struct CallRequest {
    pub target: CallTarget,
    pub args: Value,
    pub wait: bool,
}

pub(crate) enum CallTarget {
    Method { object: ObjectValue, function: Name },
    Global { script: Name, function: Name },
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub(crate) enum NativeError {
    #[error("argument {index} is missing")]
    MissingArgument { index: usize },
    #[error("argument {index} is not an object")]
    NotAnObject { index: usize },
    #[error("argument {index} is None")]
    NoneArgument { index: usize },
    #[error("it was called without an object")]
    NoSelf,
    #[error("it needs a script instance, but was called on a form without one")]
    NoInstance,
    #[error("the input layer was deleted")]
    LayerGone,
    #[error("{name} is {value}, which is no time, so the call does nothing")]
    NotATime { name: &'static str, value: f32 },
    #[error(transparent)]
    Quests(#[from] QuestHostError),
    #[error(transparent)]
    Inventory(#[from] HostInventoryError),
    #[error("only the player's inventory can be changed by a script yet")]
    NotThePlayer,
    #[error("moving items to another container is not supported yet")]
    TransferUnsupported,
    #[error("removing all items is pending a source for what it does with worn items and caps")]
    RemoveAllItemsPendingSource,
}

/// Everything a native sees: its self object, its arguments, the world, the host and the sinks.
pub(crate) struct NativeCall<'a> {
    pub self_value: Value,
    pub caller: &'a Name,
    pub args: &'a [Value],
    /// The script function making the call; `None` for a call from no frame.
    pub calling_function: Option<&'a FunctionDef>,
    pub world: &'a mut World,
    pub host: &'a dyn HostView,
    pub quests: &'a mut dyn QuestHost,
    pub sounds: &'a mut dyn SoundHost,
    pub effects: &'a mut Vec<ScriptEffect>,
    /// Events for script instances, each on a stack of its own once the native has returned.
    pub posts: &'a mut Vec<(InstanceId, Delivery)>,
    pub random: &'a mut dyn RandomSource,
    /// The token of this call should it wait on the host; a native hands it to the host in the
    /// effect that starts the work and returns [`NativeOutcome::Host`] with it.
    #[allow(
        dead_code,
        reason = "no native of the first set waits on the host; the field is the contract for those that will"
    )]
    pub latent_token: LatentToken,
}

pub(crate) struct NativeTable {
    entries: HashMap<(Name, Name), NativeFn>,
}

const STANDARD: &[&[NativeEntry]] = &[
    actor::NATIVES,
    alias::NATIVES,
    debug::NATIVES,
    game::NATIVES,
    global_variable::NATIVES,
    input_enable_layer::NATIVES,
    inventory::NATIVES,
    math::NATIVES,
    object_reference::NATIVES,
    quest::NATIVES,
    script_object::NATIVES,
    sound::NATIVES,
    utility::NATIVES,
    weather::NATIVES,
    game_pipboy::NATIVES,
    message::NATIVES,
    object_reference_doors::NATIVES,
    scene::NATIVES,
    game_perspective::NATIVES,
    object_reference_move::NATIVES,
    game_start::NATIVES,
];

/// Every native the machine implements, across all files.
pub(crate) fn standard_entries() -> impl Iterator<Item = &'static NativeEntry> {
    STANDARD.iter().copied().flatten()
}

impl NativeTable {
    pub fn standard() -> Self {
        let mut table = Self {
            entries: HashMap::new(),
        };
        table.add(standard_entries());
        table
    }

    pub fn add<'a>(&mut self, entries: impl IntoIterator<Item = &'a NativeEntry>) {
        for entry in entries {
            self.entries.insert(
                (Name::new(entry.script), Name::new(entry.function)),
                entry.call,
            );
        }
    }

    pub fn get(&self, script: &Name, function: &Name) -> Option<NativeFn> {
        self.entries
            .get(&(script.clone(), function.clone()))
            .copied()
    }
}

impl NativeCall<'_> {
    /// The calling script function as `Script.Function`, or `?` for a call from no frame.
    pub fn caller_name(&self) -> String {
        self.calling_function
            .map_or_else(|| String::from("?"), FunctionDef::qualified_name)
    }

    fn arg(&self, index: usize) -> Result<&Value, NativeError> {
        self.args
            .get(index)
            .ok_or(NativeError::MissingArgument { index })
    }

    pub fn int(&self, index: usize) -> Result<i32, NativeError> {
        self.arg(index).map(value::to_int)
    }

    pub fn float(&self, index: usize) -> Result<f32, NativeError> {
        self.arg(index).map(value::to_float)
    }

    pub fn bool(&self, index: usize) -> Result<bool, NativeError> {
        self.arg(index).map(Value::is_truthy)
    }

    pub fn string(&self, index: usize) -> Result<String, NativeError> {
        let arg = self.arg(index)?;
        Ok(value::display(arg, &*self.world))
    }

    /// An object argument; `None` when the script passed None.
    pub fn object(&self, index: usize) -> Result<Option<ObjectValue>, NativeError> {
        match self.arg(index)? {
            Value::None => Ok(None),
            Value::Object(object) => Ok(Some(*object)),
            _ => Err(NativeError::NotAnObject { index }),
        }
    }

    /// An object argument that must not be None.
    pub fn some_object(&self, index: usize) -> Result<ObjectValue, NativeError> {
        self.object(index)?
            .ok_or(NativeError::NoneArgument { index })
    }

    pub fn self_object(&self) -> Result<ObjectValue, NativeError> {
        self.self_value.as_object().ok_or(NativeError::NoSelf)
    }

    pub fn self_identity(&self) -> Result<HostIdentity, NativeError> {
        Ok(self.identity(self.self_object()?))
    }

    pub fn self_instance(&self) -> Result<InstanceId, NativeError> {
        self.self_object()?.instance.ok_or(NativeError::NoInstance)
    }

    pub fn identity(&self, object: ObjectValue) -> HostIdentity {
        self.world.identity(object.form).clone()
    }

    /// Natives have no class library to tell a descendant type apart, so the only refinement
    /// taken is a plain reference the host later reports as an `Actor`; every other form keeps
    /// the native type it is first known as.
    pub fn host_object(&mut self, form: Option<HostForm>) -> Value {
        form.map_or(Value::None, |form| {
            self.world.host_object(&form, |reported, known| {
                reported.as_str() == "Actor" && matches!(known.as_str(), "Form" | "ObjectReference")
            })
        })
    }

    /// The quest system and a read-only view of the script variables, to hand to a call that
    /// evaluates conditions; they borrow different parts of the call.
    pub fn quests_with_variables(&mut self) -> (&mut dyn QuestHost, impl VariableReader + '_) {
        (&mut *self.quests, WorldVariables::new(self.world))
    }

    /// An object argument as the reference the quest system receives: typed `Actor` when the form
    /// is known as one or an attached script extends it, else `ObjectReference`.
    pub fn reference_form(&self, object: ObjectValue) -> HostForm {
        let actor = Name::new("Actor");
        let entry = self.world.forms.get(object.form);
        let scripted_actor = object
            .instance
            .and_then(|id| self.world.instances.get(id))
            .is_some_and(|instance| instance.class.extends(&actor));
        let native_type = if scripted_actor || entry.known_type() == Some(&actor) {
            "Actor"
        } else {
            "ObjectReference"
        };
        HostForm {
            identity: entry.identity.clone(),
            native_type: native_type.to_owned(),
        }
    }

    pub fn emit(&mut self, effect: ScriptEffect) {
        self.effects.push(effect);
    }

    pub fn post(&mut self, instance: InstanceId, delivery: Delivery) {
        self.posts.push((instance, delivery));
    }
}

/// The outcome of a native that returns nothing.
fn done() -> NativeOutcome {
    NativeOutcome::Return(Value::None)
}

/// The outcome of a native that returns what the quest system answered; a refusal is an error the
/// machine logs once before it answers the default of the return type.
fn answer<T>(
    result: QuestResult<T>,
    to_value: impl FnOnce(T) -> Value,
) -> Result<NativeOutcome, NativeError> {
    Ok(NativeOutcome::Return(to_value(result?)))
}

/// The outcome of a native that returns nothing but may be refused.
fn acknowledge(result: QuestResult<()>) -> Result<NativeOutcome, NativeError> {
    answer(result, |()| Value::None)
}

#[cfg(test)]
mod fade_weather_tests;
#[cfg(test)]
mod furniture_tests;
#[cfg(test)]
mod inventory_tests;
#[cfg(test)]
mod quest_tests;
#[cfg(test)]
mod sound_tests;
#[cfg(test)]
mod vault_route_tests;

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use crate::papyrus::effects::ScriptEffect;
    use crate::papyrus::properties::parse_properties;
    use crate::papyrus::test_pex::{
        FunctionBuilder, ObjectBuilder, boolean, float, func, id, int, none, script, string,
    };
    use crate::papyrus::test_vm::{
        FunctionExt, Harness, REF, Scripts, host_form, identity, traces,
    };
    use crate::papyrus::value::Value;
    use crate::random::test_support::ScriptedRandom;

    /// A script on an `ObjectReference` whose `OnInit` is `body`, with a `Var` variable `result`.
    fn on_init(body: FunctionBuilder) -> ObjectBuilder {
        script("T")
            .parent("ObjectReference")
            .variable("result", "Var", none())
            .function(body)
    }

    fn run(harness: &mut Harness) -> (Vec<ScriptEffect>, Value) {
        let effects = harness.run();
        (effects, harness.variable(REF, "T", "result"))
    }

    fn harness_with(builder: ObjectBuilder) -> Harness {
        let mut harness = Harness::new(Scripts::with_base_types().add(builder));
        harness.attach(REF, "T");
        harness
    }

    #[test]
    fn debug_functions_report_through_effects() {
        let body = func("OnInit")
            .global_call("Debug", "Notification", "::nonevar", vec![string("hi")])
            .global_call("Debug", "MessageBox", "::nonevar", vec![string("box")])
            .global_call("Debug", "Trace", "::nonevar", vec![string("t"), int(2)]);
        let mut harness = harness_with(on_init(body));

        let (effects, _) = run(&mut harness);

        assert_eq!(
            effects,
            [
                ScriptEffect::Notify("hi".into()),
                ScriptEffect::MessageBox("box".into()),
                ScriptEffect::Trace {
                    text: "t".into(),
                    severity: 2
                },
            ]
        );
    }

    #[test]
    fn random_int_includes_both_bounds_in_either_order() {
        for (low, high) in [(10, 20), (20, 10)] {
            let body = func("OnInit")
                .local("n", "Int")
                .global_call("Utility", "RandomInt", "n", vec![int(low), int(high)])
                .op(
                    crate::papyrus::opcode::Opcode::Assign,
                    [id("result"), id("n")],
                );
            let random = ScriptedRandom::new(&[10], &[]);
            let mut harness =
                Harness::with_random(Scripts::with_base_types().add(on_init(body)), random);
            harness.attach(REF, "T");

            assert_eq!(run(&mut harness).1, Value::Int(20), "{low}..{high}");
        }
    }

    #[test]
    fn random_float_scales_the_unit_draw_into_the_range() {
        let body = func("OnInit")
            .local("x", "Float")
            .global_call("Utility", "RandomFloat", "x", vec![float(2.0), float(4.0)])
            .op(
                crate::papyrus::opcode::Opcode::Assign,
                [id("result"), id("x")],
            );
        let random = ScriptedRandom::new(&[], &[0.25]);
        let mut harness =
            Harness::with_random(Scripts::with_base_types().add(on_init(body)), random);
        harness.attach(REF, "T");

        assert_eq!(run(&mut harness).1, Value::Float(2.5));
    }

    fn player_in_combat_body() -> FunctionBuilder {
        func("OnInit")
            .local("player", "Actor")
            .local("fighting", "Bool")
            .global_call("Game", "GetPlayer", "player", vec![])
            .method("IsInCombat", id("player"), "fighting", vec![])
            .op(
                crate::papyrus::opcode::Opcode::Assign,
                [id("result"), id("fighting")],
            )
    }

    #[test]
    fn get_player_returns_the_host_player_whose_queries_ask_the_host() {
        let mut harness = harness_with(on_init(player_in_combat_body()));
        harness.host.player = Some(host_form("player", "Actor"));
        harness.host.in_combat.insert("player".into());

        assert_eq!(run(&mut harness).1, Value::Bool(true));
        assert_eq!(harness.vm.stats().errors, 0);
    }

    /// The player asks whether it has direct line of sight to `target`, naming `nodes`.
    fn player_looks_at(target: crate::papyrus::pex::Value, nodes: [&str; 2]) -> FunctionBuilder {
        func("OnInit")
            .local("player", "Actor")
            .local("seen", "Bool")
            .global_call("Game", "GetPlayer", "player", vec![])
            .method(
                "HasDirectLOS",
                id("player"),
                "seen",
                vec![target, string(nodes[0]), string(nodes[1])],
            )
            .op(
                crate::papyrus::opcode::Opcode::Assign,
                [id("result"), id("seen")],
            )
    }

    fn sight_harness(target: crate::papyrus::pex::Value, nodes: [&str; 2]) -> Harness {
        let mut harness = harness_with(on_init(player_looks_at(target, nodes)));
        harness.host.player = Some(host_form("player", "Actor"));
        harness
    }

    #[test]
    fn has_direct_los_answers_what_the_host_sees() {
        for (seen, expected) in [(true, Value::Bool(true)), (false, Value::Bool(false))] {
            let mut harness = harness_with(on_init(player_looks_at(id("self"), ["", ""])));
            harness.host.player = Some(host_form("player", "Actor"));
            if seen {
                harness
                    .quests
                    .sight
                    .insert(("player".to_owned(), REF.to_owned()));
            }

            assert_eq!(run(&mut harness).1, expected);
            assert_eq!(harness.vm.stats().errors, 0);
        }
    }

    #[test]
    fn has_direct_los_sees_no_none_target_and_runs_without_errors_for_a_named_node() {
        let mut harness = sight_harness(none(), ["", ""]);
        assert_eq!(run(&mut harness).1, Value::Bool(false));
        assert_eq!(harness.vm.stats().errors, 0);

        let mut harness = sight_harness(id("self"), ["Head", "Chest"]);
        harness
            .quests
            .sight
            .insert(("player".to_owned(), REF.to_owned()));
        assert_eq!(run(&mut harness).1, Value::Bool(true));
        assert_eq!(harness.vm.stats().errors, 0);
    }

    #[test]
    fn get_base_object_returns_the_base_form_the_host_knows_and_none_without_one() {
        let body = func("OnInit")
            .local("base", "Form")
            .method("GetBaseObject", id("self"), "base", vec![])
            .trace(id("base"));
        let mut harness = harness_with(on_init(body.clone()));
        assert_eq!(traces(&run(&mut harness).0), ["None"]);

        let mut harness = Harness::new(Scripts::with_base_types().add(on_init(body)));
        harness
            .host
            .bases
            .insert(REF.to_owned(), host_form("base", "Furniture"));
        harness.attach(REF, "T");

        assert_eq!(traces(&run(&mut harness).0), ["[Furniture <base>]"]);
        assert_eq!(harness.vm.stats().errors, 0);
    }

    #[test]
    fn the_base_object_is_one_form_however_often_it_is_asked_and_casts_only_to_its_own_type() {
        let body = func("OnInit")
            .local("first", "Form")
            .local("second", "Form")
            .local("same", "Bool")
            .local("furniture", "Furniture")
            .local("weapon", "Weapon")
            .method("GetBaseObject", id("self"), "first", vec![])
            .method("GetBaseObject", id("self"), "second", vec![])
            .op(
                crate::papyrus::opcode::Opcode::CmpEq,
                [id("same"), id("first"), id("second")],
            )
            .op(
                crate::papyrus::opcode::Opcode::Cast,
                [id("furniture"), id("first")],
            )
            .op(
                crate::papyrus::opcode::Opcode::Cast,
                [id("weapon"), id("first")],
            )
            .trace(id("same"))
            .trace(id("furniture"))
            .trace(id("weapon"));
        let scripts = Scripts::with_base_types()
            .add(script("Furniture").parent("Form"))
            .add(script("Weapon").parent("Form"))
            .add(on_init(body));
        let mut harness = Harness::new(scripts);
        harness
            .host
            .bases
            .insert(REF.to_owned(), host_form("base", "Furniture"));
        harness.attach(REF, "T");

        assert_eq!(
            traces(&run(&mut harness).0),
            ["True", "[Furniture <base>]", "None"]
        );
        assert_eq!(harness.vm.stats().errors, 0);
    }

    #[test]
    fn without_a_player_get_player_returns_none() {
        let mut harness = harness_with(on_init(player_in_combat_body()));

        let (_, result) = run(&mut harness);

        assert_eq!(result, Value::Bool(false));
        assert_eq!(harness.vm.stats().errors, 1);
    }

    #[test]
    fn object_reference_commands_become_effects() {
        let body = func("OnInit")
            .local("player", "Actor")
            .global_call("Game", "GetPlayer", "player", vec![])
            .method(
                "Activate",
                id("self"),
                "::nonevar",
                vec![id("player"), boolean(false)],
            )
            .method(
                "PlayAnimation",
                id("self"),
                "::nonevar",
                vec![string("stage2")],
            )
            .method("Disable", id("self"), "::nonevar", vec![boolean(false)])
            .method("Enable", id("self"), "::nonevar", vec![boolean(true)])
            .method(
                "BlockActivation",
                id("self"),
                "::nonevar",
                vec![boolean(true), boolean(false)],
            );
        let mut harness = harness_with(on_init(body));
        harness.host.player = Some(host_form("player", "Actor"));

        let (effects, _) = run(&mut harness);

        let target = identity(REF);
        assert_eq!(
            effects,
            [
                ScriptEffect::Activate {
                    target: target.clone(),
                    activator: Some(identity("player")),
                    default_processing_only: false,
                },
                ScriptEffect::PlayAnimation {
                    target: target.clone(),
                    name: "stage2".into(),
                },
                ScriptEffect::SetEnabled {
                    target: target.clone(),
                    enabled: false,
                },
                ScriptEffect::SetEnabled {
                    target: target.clone(),
                    enabled: true,
                },
                ScriptEffect::BlockActivation {
                    target,
                    blocked: true,
                    hide_text: false,
                },
            ]
        );
    }

    #[test]
    fn enable_and_disable_without_wait_have_the_effects_of_enable_and_disable() {
        let body = func("OnInit")
            .method(
                "DisableNoWait",
                id("self"),
                "::nonevar",
                vec![boolean(false)],
            )
            .method(
                "EnableNoWait",
                id("self"),
                "::nonevar",
                vec![boolean(false)],
            );
        let mut harness = harness_with(on_init(body));

        let (effects, _) = run(&mut harness);

        let target = identity(REF);
        assert_eq!(
            effects,
            [
                ScriptEffect::SetEnabled {
                    target: target.clone(),
                    enabled: false,
                },
                ScriptEffect::SetEnabled {
                    target,
                    enabled: true,
                },
            ]
        );
        assert_eq!(harness.vm.stats().unbound_natives.len(), 0);
    }

    fn query(name: &str) -> FunctionBuilder {
        func("OnInit")
            .local("answer", "Bool")
            .method(name, id("self"), "answer", vec![])
            .op(
                crate::papyrus::opcode::Opcode::Assign,
                [id("result"), id("answer")],
            )
    }

    #[test]
    fn object_reference_queries_ask_the_host() {
        let cases = [
            ("IsEnabled", false, true),
            ("IsEnabled", true, false),
            ("IsDisabled", false, false),
            ("IsDisabled", true, true),
            ("Is3DLoaded", false, false),
            ("Is3DLoaded", true, true),
        ];
        for (name, flagged, expected) in cases {
            let mut harness = harness_with(on_init(query(name)));
            if flagged {
                harness.host.disabled.insert(REF.into());
                harness.host.loaded.insert(REF.into());
            }
            assert_eq!(
                run(&mut harness).1,
                Value::Bool(expected),
                "{name} {flagged}"
            );
        }
    }

    #[test]
    fn is_destroyed_asks_the_host() {
        for (destroyed, expected) in [(false, false), (true, true)] {
            let mut harness = harness_with(on_init(query("IsDestroyed")));
            if destroyed {
                harness.host.destroyed.insert(REF.into());
            }
            assert_eq!(run(&mut harness).1, Value::Bool(expected), "{destroyed}");
        }
    }

    #[test]
    fn set_destroyed_becomes_an_effect_that_later_queries_of_the_run_see() {
        let body = func("OnInit")
            .local("answer", "Bool")
            .method("SetDestroyed", id("self"), "::nonevar", vec![boolean(true)])
            .method("IsDestroyed", id("self"), "answer", vec![])
            .op(
                crate::papyrus::opcode::Opcode::Assign,
                [id("result"), id("answer")],
            );
        let mut harness = harness_with(on_init(body));

        let (effects, result) = run(&mut harness);

        assert_eq!(
            effects,
            [ScriptEffect::SetDestroyed {
                target: identity(REF),
                destroyed: true
            }]
        );
        assert_eq!(result, Value::Bool(true));
    }

    #[test]
    fn a_disable_earlier_in_the_run_answers_is_disabled_before_the_host_applied_it() {
        let body = func("OnInit")
            .local("answer", "Bool")
            .method("Disable", id("self"), "::nonevar", vec![boolean(false)])
            .method("IsDisabled", id("self"), "answer", vec![])
            .op(
                crate::papyrus::opcode::Opcode::Assign,
                [id("result"), id("answer")],
            );
        let mut harness = harness_with(on_init(body));

        assert_eq!(run(&mut harness).1, Value::Bool(true));
    }

    #[test]
    fn activate_with_default_processing_only_says_so_in_its_effect() {
        let body = func("OnInit").method(
            "Activate",
            id("self"),
            "::nonevar",
            vec![none(), boolean(true)],
        );
        let mut harness = harness_with(on_init(body));

        assert_eq!(
            run(&mut harness).0,
            [ScriptEffect::Activate {
                target: identity(REF),
                activator: None,
                default_processing_only: true,
            }]
        );
    }

    /// A native type with a native function, a scripted function and a full property.
    fn quest() -> ObjectBuilder {
        script("Quest")
            .parent("Form")
            .function(func("IsRunningUnbound").native().returns("Bool"))
            .function(
                func("GetStageDone")
                    .param("aiStage", "Int")
                    .returns("Bool")
                    .ret(boolean(true)),
            )
            .accessor_property(
                "Priority",
                "Int",
                Some(func("Priority").returns("Int").ret(int(5))),
                None,
            )
    }

    /// Attaches `user` with its property `TheQuest` naming a form the host never reported.
    fn harness_with_quest_property(scripts: Scripts, user: ObjectBuilder) -> Harness {
        let mut harness = Harness::new(scripts.add(user));
        let properties = parse_properties(
            r#"[{"name": "TheQuest", "type": "object", "value": {"form_key": "quest", "alias": -1}}]"#,
        )
        .unwrap();
        harness.attach_with(REF, "T", &properties);
        harness
    }

    /// The shape of `V111BedScript` calling the scripted `GetStageDone` of `Quest.pex` on a
    /// `Quest` property whose form the host never reported.
    #[test]
    fn a_property_form_reaches_the_functions_and_properties_of_its_declared_type() {
        let user = on_init(
            func("OnInit")
                .local("running", "Bool")
                .local("done", "Bool")
                .local("priority", "Int")
                .method("IsRunningUnbound", id("::Quest_var"), "running", vec![])
                .method("GetStageDone", id("::Quest_var"), "done", vec![int(10)])
                .op(
                    crate::papyrus::opcode::Opcode::PropGet,
                    [id("Priority"), id("::Quest_var"), id("priority")],
                )
                .trace(id("running"))
                .trace(id("done"))
                .trace(id("priority")),
        )
        .variable("::Quest_var", "Quest", none())
        .auto_property("TheQuest", "Quest", "::Quest_var");
        let mut harness =
            harness_with_quest_property(Scripts::with_base_types().add(quest()), user);

        let traced = traces(&harness.run());

        let stats = harness.vm.stats();
        assert_eq!(traced, ["False", "True", "5"]);
        assert_eq!(
            stats.unbound_natives.get("Quest.IsRunningUnbound"),
            Some(&1)
        );
        assert_eq!(stats.errors, 0);
    }

    /// A property declaring a script type tells the native type the form has, not that the
    /// machine holds an instance of that script for it: the script's own functions stay out of
    /// reach and the stack goes on.
    #[test]
    fn a_property_of_a_script_type_reaches_only_the_native_type_the_script_extends() {
        let quest_script = script("MyQuestScript")
            .parent("Quest")
            .variable("count", "Int", int(3))
            .function(func("Count").returns("Int").ret(id("count")));
        let user = on_init(
            func("OnInit")
                .local("done", "Bool")
                .local("count", "Int")
                .local("seen", "MyQuestScript")
                .method("GetStageDone", id("::Quest_var"), "done", vec![int(10)])
                .method("Count", id("::Quest_var"), "count", vec![])
                .op(
                    crate::papyrus::opcode::Opcode::Cast,
                    [id("seen"), id("::Quest_var")],
                )
                .trace(id("done"))
                .trace(id("count"))
                .trace(id("seen")),
        )
        .variable("::Quest_var", "MyQuestScript", none())
        .auto_property("TheQuest", "MyQuestScript", "::Quest_var");
        let scripts = Scripts::with_base_types().add(quest()).add(quest_script);
        let mut harness = harness_with_quest_property(scripts, user);

        let traced = traces(&harness.run());

        assert_eq!(traced, ["True", "0", "None"]);
        assert_eq!(
            harness.vm.stats().errors,
            1,
            "Count has no instance to run in"
        );
        assert_eq!(harness.vm.stats().stacks_alive, 0);
    }

    #[test]
    fn get_linked_ref_follows_the_unnamed_link_or_the_keyword() {
        let body = func("OnInit")
            .local("plain", "ObjectReference")
            .local("keyed", "ObjectReference")
            .method("GetLinkedRef", id("self"), "plain", vec![none()])
            .method(
                "GetLinkedRef",
                id("self"),
                "keyed",
                vec![id("::Keyword_var")],
            )
            .trace(id("plain"))
            .trace(id("keyed"));
        let builder = on_init(body)
            .variable("::Keyword_var", "Keyword", none())
            .auto_property("LinkKeyword", "Keyword", "::Keyword_var");
        let mut harness = Harness::new(Scripts::with_base_types().add(builder));
        let keyword = parse_properties(
            r#"[{"name": "LinkKeyword", "type": "object", "value": {"form_key": "kw", "alias": -1}}]"#,
        )
        .unwrap();
        harness.attach_with(REF, "T", &keyword);
        harness
            .host
            .linked
            .insert((REF.into(), None), host_form("pipboy", "ObjectReference"));
        harness.host.linked.insert(
            (REF.into(), Some("kw".into())),
            host_form("door", "ObjectReference"),
        );

        let traces = crate::papyrus::test_vm::traces(&harness.run());

        assert_eq!(
            traces,
            ["[ObjectReference <pipboy>]", "[ObjectReference <door>]"]
        );
    }

    #[test]
    fn unbound_natives_return_the_default_of_their_return_type_and_are_counted() {
        let natives = script("T")
            .parent("ObjectReference")
            .variable("b", "Bool", boolean(true))
            .variable("i", "Int", int(9))
            .variable("f", "Float", float(9.0))
            .variable("s", "String", string("x"))
            .variable("o", "Location", none())
            .function(func("NativeBool").native().returns("Bool"))
            .function(func("NativeInt").native().returns("Int"))
            .function(func("NativeFloat").native().returns("Float"))
            .function(func("NativeString").native().returns("String"))
            .function(func("NativeVoid").native())
            .function(
                func("OnInit")
                    .method("NativeBool", id("self"), "b", vec![])
                    .method("NativeInt", id("self"), "i", vec![])
                    .method("NativeFloat", id("self"), "f", vec![])
                    .method("NativeString", id("self"), "s", vec![])
                    .method("GetCurrentLocation", id("self"), "o", vec![])
                    .method("NativeVoid", id("self"), "::nonevar", vec![])
                    .method("NativeVoid", id("self"), "::nonevar", vec![]),
            );
        let mut harness = harness_with(natives);
        harness.run();

        let values: Vec<Value> = ["b", "i", "f", "s", "o"]
            .iter()
            .map(|name| harness.variable(REF, "T", name))
            .collect();
        assert_eq!(
            values,
            [
                Value::Bool(false),
                Value::Int(0),
                Value::Float(0.0),
                Value::string(""),
                Value::None
            ]
        );
        let expected: BTreeMap<String, u64> = [
            ("ObjectReference.GetCurrentLocation", 1),
            ("T.NativeBool", 1),
            ("T.NativeFloat", 1),
            ("T.NativeInt", 1),
            ("T.NativeString", 1),
            ("T.NativeVoid", 2),
        ]
        .into_iter()
        .map(|(name, count)| (name.to_owned(), count))
        .collect();
        let stats = harness.vm.stats();
        assert_eq!(stats.unbound_natives, expected);
        assert_eq!(stats.errors, 0);
    }

    #[test]
    fn a_native_that_needs_a_script_logs_on_a_plain_form_and_the_caller_continues() {
        let body = func("OnInit")
            .local("player", "Actor")
            .global_call("Game", "GetPlayer", "player", vec![])
            .method(
                "StartTimer",
                id("player"),
                "::nonevar",
                vec![float(1.0), int(0)],
            )
            .op(
                crate::papyrus::opcode::Opcode::Assign,
                [id("result"), boolean(true)],
            );
        let mut harness = harness_with(on_init(body));
        harness.host.player = Some(host_form("player", "Actor"));

        assert_eq!(run(&mut harness).1, Value::Bool(true));
        assert_eq!(harness.vm.stats().errors, 1);
    }

    #[test]
    fn the_standard_table_holds_every_native_of_the_first_set() {
        let table = super::NativeTable::standard();
        let expected = [
            ("Debug", "Notification"),
            ("debug", "TRACE"),
            ("Debug", "MessageBox"),
            ("Utility", "Wait"),
            ("Utility", "RandomInt"),
            ("Utility", "RandomFloat"),
            ("Game", "GetPlayer"),
            ("ObjectReference", "Activate"),
            ("ObjectReference", "PlayAnimation"),
            ("ObjectReference", "Enable"),
            ("ObjectReference", "Disable"),
            ("ObjectReference", "EnableNoWait"),
            ("ObjectReference", "DisableNoWait"),
            ("ObjectReference", "IsDisabled"),
            ("ObjectReference", "GetLinkedRef"),
            ("ObjectReference", "BlockActivation"),
            ("ObjectReference", "Is3DLoaded"),
            ("ObjectReference", "SetDestroyed"),
            ("ObjectReference", "IsDestroyed"),
            ("Actor", "IsInCombat"),
            ("ScriptObject", "StartTimer"),
            ("ScriptObject", "CancelTimer"),
        ];
        for (script, function) in expected {
            let found = table.get(&script.into(), &function.into());
            assert!(found.is_some(), "{script}.{function}");
        }
        assert!(table.get(&"Actor".into(), &"Activate".into()).is_none());
    }
}
