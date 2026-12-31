//! [`ScriptVm`], the public face of the virtual machine: events in, effects out.

use std::collections::BTreeMap;
use std::time::Duration;

use crate::random::RandomSource;

use super::effects::{
    HostForm, HostIdentity, HostView, NoQuests, NoSounds, QuestHost, ScriptEffect, SoundHost,
    VariableReader,
};
use super::exec::{Callee, CastArguments};
use super::library::{Library, LoadError, ScriptOutline, ScriptSource};
use super::machine::{ErrorKind, Machine};
use super::name::Name;
use super::natives::NativeTable;
use super::properties::PropertyInput;
use super::scheduler::{Budget, LatentToken, Origin, StackId, TimeBudget};
use super::value::Value;
use super::variables::WorldVariables;

mod script_variable;

pub use script_variable::{ScriptVariable, UnknownVariable, VariableValue};

/// Runs compiled Papyrus scripts attached to host forms. It never touches host state: the host
/// posts events, runs the machine once per frame with a budget and applies the returned effects.
/// Script errors are logged and counted, never returned.
pub struct ScriptVm {
    machine: Machine,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VmStats {
    pub stacks_alive: usize,
    pub instances: usize,
    pub instructions_executed: u64,
    pub errors: u64,
    /// The errors of each kind that happened, by the kind's label.
    pub errors_by_kind: Vec<(&'static str, u64)>,
    /// Calls of native functions without an implementation, by `Script.Function`.
    pub unbound_natives: BTreeMap<String, u64>,
}

/// A form whose event `event` gained its first script registered for it as a remote event
/// (`listened`), or lost its last one. The host posts a listened event of a form even when the
/// form has no scripts of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListenChange {
    pub form: HostIdentity,
    pub event: String,
    pub listened: bool,
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("cannot attach the script {script}: {cause}")]
pub struct AttachError {
    pub script: String,
    pub cause: LoadError,
}

/// Why [`ScriptVm::call_function`] started nothing.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CallError {
    #[error("the form {form} carries no instance of the script {script}")]
    NoInstance { form: String, script: String },
    #[error("the script {script} has no function {function} in the state its instance is in")]
    NoSuchFunction { script: String, function: String },
    #[error("{0}")]
    WrongArgumentCount(String),
    #[error("{script}.{function} is native and cannot start a stack of its own")]
    NativeFunction { script: String, function: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("no script waits on the latent token {0:?}")]
pub struct UnknownLatent(pub LatentToken);

/// Whether the native type `reported` is `known` or one of its descendants; a type the library
/// cannot load is no descendant.
fn is_descendant(library: &mut Library, reported: &Name, known: &Name) -> bool {
    library
        .class(reported)
        .is_ok_and(|class| class.extends(known))
}

impl ScriptVm {
    pub fn new(source: impl ScriptSource + 'static, random: Box<dyn RandomSource>) -> Self {
        Self::with_natives(source, random, NativeTable::standard())
    }

    pub fn with_boxed_source(source: Box<dyn ScriptSource>, random: Box<dyn RandomSource>) -> Self {
        Self {
            machine: Machine::new(Library::new(source), NativeTable::standard(), random),
        }
    }

    pub(crate) fn with_natives(
        source: impl ScriptSource + 'static,
        random: Box<dyn RandomSource>,
        natives: NativeTable,
    ) -> Self {
        Self {
            machine: Machine::new(Library::new(Box::new(source)), natives, random),
        }
    }

    /// Loads and links the script `name` and its parents now, so the first attach of a script
    /// extending it does not pay for them.
    pub fn preload(&mut self, name: &str) -> Result<(), LoadError> {
        self.machine.library.class(&Name::new(name)).map(|_| ())
    }

    /// Whether the script `name` was loaded already, linked or failed.
    pub fn is_known(&self, name: &str) -> bool {
        self.machine.library.is_known(&Name::new(name))
    }

    /// What the script source knows of `name` without loading it (see [`ScriptOutline`]).
    pub fn outline(&self, name: &str) -> Option<ScriptOutline> {
        self.machine.library.outline(name)
    }

    /// Makes a form known with its host id and native type, so casts and native calls on it work
    /// before any script is attached to it.
    pub fn register_form(&mut self, form: &HostForm) {
        self.machine.world.forms.register(form, |reported, known| {
            is_descendant(&mut self.machine.library, reported, known)
        });
    }

    /// The form as an object value, for event arguments.
    pub fn form_value(&mut self, form: &HostForm) -> Value {
        self.machine.world.host_object(form, |reported, known| {
            is_descendant(&mut self.machine.library, reported, known)
        })
    }

    /// Attaches an instance of `script` to the form; its `OnInit` runs in the next run.
    pub fn attach(
        &mut self,
        form: &HostForm,
        script: &str,
        properties: &[PropertyInput],
    ) -> Result<(), AttachError> {
        let handle = self.machine.world.forms.register(form, |reported, known| {
            is_descendant(&mut self.machine.library, reported, known)
        });
        self.machine
            .attach(handle, &Name::new(script), properties)
            .map(|_| ())
            .map_err(|cause| AttachError {
                script: script.to_owned(),
                cause,
            })
    }

    /// Removes every script instance of the form; stacks running in them end and their
    /// registrations for other objects' events are forgotten.
    pub fn detach(&mut self, form: &HostIdentity) {
        if let Some(handle) = self.machine.world.forms.find(form) {
            self.machine.detach(handle);
        }
    }

    /// Whether a stack runs or waits in a script of the form, or an event waits behind an
    /// instance's `OnInit`: removing the form's scripts now would end work. A form the machine
    /// never saw is not busy.
    pub fn is_busy(&self, form: &HostIdentity) -> bool {
        self.machine
            .world
            .forms
            .find(form)
            .is_some_and(|handle| self.machine.is_busy(handle))
    }

    /// What keeps the form busy (see [`Machine::describe_busy`]); nothing for a form the machine
    /// never saw.
    pub fn describe_busy(&self, form: &HostIdentity) -> Vec<String> {
        self.machine
            .world
            .forms
            .find(form)
            .map_or_else(Vec::new, |handle| self.machine.describe_busy(handle))
    }

    /// How many timers are started and not expired.
    pub fn timer_count(&self) -> usize {
        self.machine.timer_count()
    }

    /// How many stacks of the game start sleep (see [`Self::set_clock_scope`]).
    #[cfg(test)]
    pub fn start_set_sleepers(&self) -> usize {
        self.machine.start_set_sleepers()
    }

    /// Whether a script attached to the form handles `event` in its current state; a form the
    /// machine never saw handles nothing.
    pub fn handles_event(&self, form: &HostIdentity, event: &str) -> bool {
        self.machine
            .world
            .forms
            .find(form)
            .is_some_and(|handle| self.machine.handles_event(handle, &Name::new(event)))
    }

    /// Sends an event to every script attached to the form, then to every script registered for
    /// it as a remote event (see [`ScriptVm::take_listen_changes`]); a form neither has ignores
    /// it, as does a form the machine never saw.
    pub fn post_event(
        &mut self,
        event: &str,
        target: &HostIdentity,
        args: &[Value],
        origin: Origin,
    ) {
        if let Some(handle) = self.machine.world.forms.find(target) {
            self.machine
                .post_event(handle, &Name::new(event), args, origin);
        }
    }

    /// Gives the clock to the stacks of the game start only: those running or starting in a
    /// script of these forms, and every stack they spawn by script means. Every other sleeping
    /// stack and every timer stands still until the scope is lifted with `None`. A form the
    /// machine never saw has no stacks.
    pub fn set_clock_scope(&mut self, forms: Option<&[HostIdentity]>) {
        let world = &self.machine.world;
        self.machine.clock_scope = forms.map(|forms| {
            forms
                .iter()
                .filter_map(|form| world.forms.find(form))
                .collect()
        });
    }

    /// Sends `OnAnimationEvent(sender, name)` to the scripts registered for the animation event
    /// `name` of the reference `sender`, and to no other; a reference nobody registered for, or
    /// the machine never saw, ignores it.
    pub fn post_animation_event(&mut self, sender: &HostIdentity, name: &str) {
        if let Some(handle) = self.machine.world.forms.find(sender) {
            self.machine.post_animation_event(handle, name);
        }
    }

    /// The forms and events whose remote registrations changed between none and some since the
    /// last call, each once with where it ended up, in no particular order. The host keeps the
    /// listened pairs to know which events of forms without scripts to post.
    pub fn take_listen_changes(&mut self) -> Vec<ListenChange> {
        let world = &mut self.machine.world;
        world
            .registrations
            .take_listen_changes()
            .into_iter()
            .map(|(form, event, listened)| ListenChange {
                form: world.forms.get(form).identity.clone(),
                event: event.to_string(),
                listened,
            })
            .collect()
    }

    /// Starts `function` of the instance of `script` (or of a script extending it) attached to
    /// `form` on a stack of its own, with `args` cast to its parameter types; it runs within the
    /// budget of the coming runs and nobody waits for it. The function is the one of the state
    /// the instance is in now.
    ///
    /// ASSUMED: like a call from another script, it does not wait for the instance's `OnInit`;
    /// it only queues for the instance's lock.
    pub fn call_function(
        &mut self,
        form: &HostIdentity,
        script: &str,
        function: &str,
        args: &[Value],
        origin: Origin,
    ) -> Result<StackId, CallError> {
        let (script, name) = (Name::new(script), Name::new(function));
        let world = &self.machine.world;
        let instance = world.forms.find(form).and_then(|handle| {
            world
                .forms
                .get(handle)
                .attached
                .iter()
                .copied()
                .find(|&id| {
                    world
                        .instances
                        .get(id)
                        .is_some_and(|instance| instance.class.extends(&script))
                })
        });
        let Some(instance) = instance else {
            return Err(CallError::NoInstance {
                form: form.key.clone(),
                script: script.to_string(),
            });
        };
        let found = world
            .instances
            .get(instance)
            .and_then(|found| found.class.function(&found.state, &name).cloned());
        let Some(found) = found else {
            return Err(CallError::NoSuchFunction {
                script: script.to_string(),
                function: name.to_string(),
            });
        };
        if found.is_native {
            return Err(CallError::NativeFunction {
                script: found.script.to_string(),
                function: found.name.to_string(),
            });
        }
        let CastArguments { values, mismatches } = self
            .machine
            .cast_arguments(&found, args)
            .map_err(CallError::WrongArgumentCount)?;
        for mismatch in &mismatches {
            self.machine
                .report_unlocated(ErrorKind::ArgumentTypeMismatch, mismatch);
        }
        let callee = Callee {
            function: found,
            instance: Some(instance),
            self_value: self.machine.instance_object(instance),
        };
        Ok(self
            .machine
            .spawn_call(callee, values, origin.is_game_start()))
    }

    /// The stacks that ended since the last call, whether they finished, failed or were removed.
    pub fn take_finished_stacks(&mut self) -> Vec<StackId> {
        std::mem::take(&mut self.machine.finished)
    }

    /// The host latent calls whose waiting stack ended (its object's scripts were removed) since
    /// the last call: the host must not complete them, and forgets what it keeps for them.
    pub fn take_ended_latents(&mut self) -> Vec<LatentToken> {
        std::mem::take(&mut self.machine.ended_latents)
    }

    /// Resumes the stack waiting on a host-completed latent call with the call's result.
    pub fn complete_latent(
        &mut self,
        token: LatentToken,
        value: Value,
    ) -> Result<(), UnknownLatent> {
        if self.machine.complete_latent(token, value) {
            Ok(())
        } else {
            Err(UnknownLatent(token))
        }
    }

    /// Advances waits and timers by `dt` seconds, then runs scripts for at most `budget` of wall
    /// time.
    pub fn run(&mut self, dt: f32, budget: Duration, host: &dyn HostView) -> Vec<ScriptEffect> {
        self.run_with_budget(dt, &mut TimeBudget::new(budget), host)
    }

    /// A run without a quest system: the natives that need one fail with an unknown form.
    pub fn run_with_budget(
        &mut self,
        dt: f32,
        budget: &mut dyn Budget,
        host: &dyn HostView,
    ) -> Vec<ScriptEffect> {
        self.run_with_host(dt, budget, host, &mut NoQuests, &mut NoSounds)
    }

    /// Like [`Self::run_with_budget`], with the quest system the natives change at once and the
    /// sounds they start.
    pub fn run_with_host(
        &mut self,
        dt: f32,
        budget: &mut dyn Budget,
        host: &dyn HostView,
        quests: &mut dyn QuestHost,
        sounds: &mut dyn SoundHost,
    ) -> Vec<ScriptEffect> {
        self.machine.run(dt, budget, host, quests, sounds)
    }

    /// An Int, Float or Bool variable of a live script instance, as the number a condition
    /// compares (Bool as 0 or 1). `script` names the script on the form; `None` searches every
    /// script attached to the form, as a quest condition does. Nothing is attached, loaded or
    /// registered: a form the machine never saw, a script with no instance, a missing variable
    /// and any other type answer `None`.
    pub fn read_variable(
        &self,
        form_key: &str,
        script: Option<&str>,
        variable: &str,
    ) -> Option<f32> {
        let variables = WorldVariables::new(&self.machine.world);
        let form = HostIdentity {
            host_id: None,
            key: form_key.to_owned(),
        };
        match script {
            Some(script) => variables.reference_variable(&form, script, variable),
            None => variables.quest_variable(&form, variable),
        }
    }

    /// How many instructions the machine has executed, cheaper to ask than [`Self::stats`].
    pub fn instructions_executed(&self) -> u64 {
        self.machine.diagnostics.instructions
    }

    pub fn stats(&self) -> VmStats {
        let diagnostics = &self.machine.diagnostics;
        VmStats {
            stacks_alive: self.machine.stacks.len(),
            instances: self.machine.world.instances.len(),
            instructions_executed: diagnostics.instructions,
            errors: diagnostics.errors,
            errors_by_kind: diagnostics.errors_by_kind(),
            unbound_natives: diagnostics.unbound_natives_by_name(),
        }
    }

    #[cfg(test)]
    pub(crate) fn machine(&self) -> &Machine {
        &self.machine
    }

    #[cfg(test)]
    pub(crate) fn machine_mut(&mut self) -> &mut Machine {
        &mut self.machine
    }
}

#[cfg(test)]
mod tests {
    use crate::papyrus::Origin;
    use crate::papyrus::effects::ScriptEffect;
    use crate::papyrus::library::LoadError;
    use crate::papyrus::opcode::Opcode;
    use crate::papyrus::properties::parse_properties;
    use crate::papyrus::test_pex::{boolean, float, func, id, int, none, script, string};
    use crate::papyrus::test_vm::{
        FunctionExt, Harness, REF, Scripts, host_form, identity, traces,
    };
    use crate::papyrus::value::Value;

    #[test]
    fn a_script_without_a_compiled_file_is_refused_and_the_machine_keeps_running() {
        let mut harness = Harness::new(
            Scripts::with_base_types()
                .add(script("T").function(func("OnInit").trace(string("ran")))),
        );

        let error = harness
            .vm
            .attach(&host_form("a", "ObjectReference"), "Ghost", &[])
            .unwrap_err();
        harness.attach("b", "T");

        assert_eq!(error.cause, LoadError::Missing);
        assert_eq!(traces(&harness.run()), ["ran"]);
        assert_eq!(harness.vm.stats().instances, 1);
    }

    #[test]
    fn attached_property_values_fill_the_auto_properties() {
        let builder = script("T")
            .struct_def("Pair", &[("a", "Int", int(0)), ("b", "String", none())])
            .variable("::Count_var", "Int", none())
            .variable("::Speed_var", "Float", none())
            .variable("::Name_var", "String", none())
            .variable("::Target_var", "ObjectReference", none())
            .variable("::Pair_var", "T#Pair", none())
            .variable("::List_var", "Int[]", none())
            .auto_property("Count", "Int", "::Count_var")
            .auto_property("Speed", "Float", "::Speed_var")
            .auto_property("Name", "String", "::Name_var")
            .auto_property("Target", "ObjectReference", "::Target_var")
            .auto_property("Pair", "T#Pair", "::Pair_var")
            .auto_property("List", "Int[]", "::List_var")
            .function(
                func("OnInit")
                    .trace(crate::papyrus::test_pex::id("::Target_var"))
                    .trace(crate::papyrus::test_pex::id("::Pair_var"))
                    .trace(crate::papyrus::test_pex::id("::List_var")),
            );
        let properties = parse_properties(
            r#"[
                {"name": "count", "type": "int", "value": 3},
                {"name": "Speed", "type": "int", "value": 2},
                {"name": "Name", "type": "string", "value": "door"},
                {"name": "Target", "type": "object", "value": {"form_key": "pipboy", "alias": -1}},
                {"name": "Pair", "type": "struct", "value": [
                    {"name": "b", "type": "string", "value": "x"},
                    {"name": "missing", "type": "int", "value": 1}
                ]},
                {"name": "List", "type": "int_array", "value": [4, 5]},
                {"name": "Unknown", "type": "int", "value": 1}
            ]"#,
        )
        .unwrap();
        let mut harness = Harness::new(Scripts::with_base_types().add(builder));
        harness
            .vm
            .register_form(&host_form("pipboy", "ObjectReference"));
        harness.attach_with(REF, "T", &properties);

        let traces = traces(&harness.run());

        assert_eq!(harness.variable(REF, "T", "::Count_var"), Value::Int(3));
        assert_eq!(harness.variable(REF, "T", "::Speed_var"), Value::Float(2.0));
        assert_eq!(
            harness.variable(REF, "T", "::Name_var"),
            Value::string("door")
        );
        assert_eq!(
            traces,
            [
                "[ObjectReference <pipboy>]",
                "[T#Pair <a=0, b=x>]",
                "[4, 5]"
            ]
        );
        assert_eq!(harness.vm.stats().errors, 0);
    }

    #[test]
    fn a_property_naming_a_form_the_host_never_reported_still_gets_a_form() {
        let builder = script("T")
            .variable("::Target_var", "ObjectReference", none())
            .auto_property("Target", "ObjectReference", "::Target_var")
            .function(func("OnInit").trace(crate::papyrus::test_pex::id("::Target_var")));
        let properties = parse_properties(
            r#"[{"name": "Target", "type": "object", "value": {"form_key": "unknown", "alias": -1}}]"#,
        )
        .unwrap();
        let mut harness = Harness::new(Scripts::with_base_types().add(builder));
        harness.attach_with(REF, "T", &properties);

        assert_eq!(traces(&harness.run()), ["[ObjectReference <unknown>]"]);
    }

    #[test]
    fn stats_count_instances_stacks_and_instructions() {
        let builder = script("T").function(func("OnActivate").trace(string("x")));
        let mut harness = Harness::new(Scripts::with_base_types().add(builder));
        harness.attach("a", "T");
        harness.attach("b", "T");
        harness.post("OnActivate", "a", &[]);
        let before = harness.vm.stats();

        harness.run();

        let after = harness.vm.stats();
        assert_eq!((before.instances, before.stacks_alive), (2, 2));
        assert_eq!((after.instances, after.stacks_alive), (2, 0));
        assert_eq!(after.instructions_executed, 3);
    }

    #[test]
    fn events_and_detaches_for_unknown_forms_are_ignored() {
        let mut harness = Harness::new(Scripts::with_base_types());
        harness.post("OnActivate", "nobody", &[]);
        harness.vm.detach(&identity("nobody"));
        harness.run();

        assert_eq!(harness.vm.stats(), crate::papyrus::vm::VmStats::default());
    }

    /// The shape of `MQ102PipboyTakeFurnitureScript`: when the player activates the furniture
    /// outside combat, the linked Pip-Boy model is disabled.
    fn known_type(harness: &Harness, key: &str) -> String {
        let machine = harness.vm.machine();
        let handle = machine
            .world
            .forms
            .find(&identity(key))
            .expect("a known form");
        machine
            .world
            .forms
            .get(handle)
            .known_type()
            .expect("a known type")
            .to_string()
    }

    #[test]
    fn a_form_keeps_the_most_derived_native_type_it_is_registered_as() {
        let mut harness = Harness::new(Scripts::with_base_types());
        harness.vm.register_form(&host_form("npc", "Actor"));
        harness
            .vm
            .register_form(&host_form("npc", "ObjectReference"));
        harness
            .vm
            .register_form(&host_form("chair", "ObjectReference"));
        harness.vm.register_form(&host_form("chair", "Actor"));

        assert_eq!(known_type(&harness, "npc"), "Actor");
        assert_eq!(known_type(&harness, "chair"), "Actor");
    }

    fn pipboy_take() -> Harness {
        use crate::papyrus::opcode::Opcode;
        use crate::papyrus::test_pex::{boolean, id};
        let builder = script("PipboyTake").parent("ObjectReference").function(
            func("OnActivate")
                .param("akActionRef", "ObjectReference")
                .local("::player", "Actor")
                .local("::ok", "Bool")
                .local("::fighting", "Bool")
                .local("::linked", "ObjectReference")
                .global_call("Game", "GetPlayer", "::player", vec![])
                .op(
                    Opcode::CmpEq,
                    [id("::ok"), id("akActionRef"), id("::player")],
                )
                .op(Opcode::JmpF, [id("::ok"), int(5)])
                .method("IsInCombat", id("::player"), "::fighting", vec![])
                .op(Opcode::JmpT, [id("::fighting"), int(3)])
                .method("GetLinkedRef", id("self"), "::linked", vec![none()])
                .method("Disable", id("::linked"), "::nonevar", vec![boolean(false)]),
        );
        let mut harness = Harness::new(Scripts::with_base_types().add(builder));
        harness.host.player = Some(host_form("player", "Actor"));
        harness
            .host
            .linked
            .insert((REF.into(), None), host_form("pipboy", "ObjectReference"));
        harness.attach(REF, "PipboyTake");
        harness.run();
        harness
    }

    #[test]
    fn the_pipboy_take_script_disables_the_linked_pipboy_when_the_player_takes_it() {
        let mut harness = pipboy_take();
        let player = harness.vm.form_value(&host_form("player", "Actor"));
        harness.post("OnActivate", REF, &[player]);

        assert_eq!(
            harness.run(),
            [ScriptEffect::SetEnabled {
                target: identity("pipboy"),
                enabled: false
            }]
        );
    }

    #[test]
    fn the_pipboy_take_script_ignores_other_activators_and_a_player_in_combat() {
        let mut harness = pipboy_take();
        let npc = harness.vm.form_value(&host_form("npc", "Actor"));
        harness.post("OnActivate", REF, &[npc]);
        assert_eq!(harness.run(), []);

        harness.host.in_combat.insert("player".into());
        let player = harness.vm.form_value(&host_form("player", "Actor"));
        harness.post("OnActivate", REF, &[player]);
        assert_eq!(harness.run(), []);
        assert_eq!(harness.vm.stats().errors, 0);
    }

    /// `T` on [`REF`] with `Fragment(Int n)`, which traces `n`, after its `OnInit` ran.
    fn fragment_harness() -> Harness {
        let builder = script("T").parent("ObjectReference").function(
            func("Fragment")
                .param("n", "Int")
                .trace(crate::papyrus::test_pex::id("n")),
        );
        let mut harness = Harness::new(Scripts::with_base_types().add(builder));
        harness.attach(REF, "T");
        harness.run();
        harness
    }

    #[test]
    fn call_function_starts_the_function_on_a_stack_of_its_own_in_the_next_run() {
        let mut harness = fragment_harness();

        let started = harness.vm.call_function(
            &identity(REF),
            "t",
            "fragment",
            &[Value::Float(7.9)],
            Origin::Engine,
        );

        assert!(started.is_ok(), "{started:?}");
        assert_eq!(harness.vm.stats().stacks_alive, 1);
        assert_eq!(traces(&harness.run()), ["7"]);
    }

    #[test]
    fn call_function_refuses_what_it_cannot_start_and_starts_nothing() {
        let mut harness = fragment_harness();
        let cases = [
            ("other", "T", "Fragment", 1, "NoInstance"),
            (REF, "Missing", "Fragment", 1, "NoInstance"),
            (REF, "T", "Missing", 1, "NoSuchFunction"),
            (REF, "T", "Fragment", 2, "WrongArgumentCount"),
            (REF, "T", "Disable", 1, "NativeFunction"),
        ];
        for (form, script, function, count, expected) in cases {
            let args = vec![Value::Int(1); count];
            let refused = harness
                .vm
                .call_function(&identity(form), script, function, &args, Origin::Engine)
                .unwrap_err();
            assert!(format!("{refused:?}").starts_with(expected), "{refused:?}");
        }
        assert_eq!(harness.vm.stats().stacks_alive, 0);
    }

    /// `T` on [`REF`] with `Pause`, which waits for one second and then traces.
    fn pausing_harness() -> Harness {
        let builder = script("T")
            .parent("ObjectReference")
            .function(crate::papyrus::test_vm::wait(func("Pause"), 1.0).trace(string("done")));
        let mut harness = Harness::new(Scripts::with_base_types().add(builder));
        harness.attach(REF, "T");
        harness.run();
        harness.vm.take_finished_stacks();
        harness
    }

    fn start_pause(harness: &mut Harness) -> crate::papyrus::StackId {
        harness
            .vm
            .call_function(&identity(REF), "t", "pause", &[], Origin::Engine)
            .unwrap()
    }

    #[test]
    fn a_stack_is_reported_once_when_it_finishes_and_not_while_it_waits() {
        let mut harness = pausing_harness();
        let stack = start_pause(&mut harness);

        harness.run();
        assert_eq!(harness.vm.take_finished_stacks(), []);

        harness.run_for(2.0, 1000);
        assert_eq!(harness.vm.take_finished_stacks(), [stack]);
        assert_eq!(harness.vm.take_finished_stacks(), []);
    }

    #[test]
    fn a_stack_ended_by_removing_its_forms_scripts_is_reported_as_finished() {
        let mut harness = pausing_harness();
        let stack = start_pause(&mut harness);
        harness.run();

        harness.vm.detach(&identity(REF));

        assert_eq!(harness.vm.take_finished_stacks(), [stack]);
    }

    #[test]
    fn call_function_names_distinct_stacks_and_each_one_is_reported() {
        let mut harness = pausing_harness();
        let first = start_pause(&mut harness);
        let second = start_pause(&mut harness);

        harness.run();
        harness.run_for(2.0, 1000);

        assert_ne!(first, second);
        let mut finished = harness.vm.take_finished_stacks();
        finished.sort();
        assert_eq!(finished, [first, second]);
    }

    fn variable_harness() -> Harness {
        let first = script("First")
            .parent("ObjectReference")
            .variable("count", "Int", int(3))
            .variable("ratio", "Float", float(1.5))
            .variable("flag", "Bool", boolean(true))
            .variable("name", "String", string("x"));
        let second = script("Second")
            .parent("ObjectReference")
            .variable("count", "Int", int(9));
        let mut harness = Harness::new(Scripts::with_base_types().add(first).add(second));
        harness.attach(REF, "First");
        harness.attach(REF, "Second");
        harness
    }

    #[test]
    fn read_variable_answers_int_float_and_bool_as_numbers_and_nothing_else() {
        let harness = variable_harness();
        let read = |variable| harness.vm.read_variable(REF, Some("First"), variable);

        assert_eq!(read("count"), Some(3.0));
        assert_eq!(read("ratio"), Some(1.5));
        assert_eq!(read("flag"), Some(1.0));
        assert_eq!(read("name"), None);
        assert_eq!(read("missing"), None);
    }

    #[test]
    fn read_variable_tells_two_scripts_with_one_variable_name_apart() {
        let harness = variable_harness();

        assert_eq!(
            harness.vm.read_variable(REF, Some("second"), "COUNT"),
            Some(9.0)
        );
        assert_eq!(
            harness.vm.read_variable(REF, Some("First"), "count"),
            Some(3.0)
        );
    }

    #[test]
    fn read_variable_without_a_script_name_searches_every_script_of_the_form() {
        let harness = variable_harness();

        assert_eq!(harness.vm.read_variable(REF, None, "ratio"), Some(1.5));
        assert_eq!(harness.vm.read_variable(REF, None, "missing"), None);
    }

    #[test]
    fn read_variable_of_a_script_without_an_instance_or_an_unseen_form_is_none_and_adds_nothing() {
        let harness = variable_harness();

        assert_eq!(harness.vm.read_variable(REF, Some("Third"), "count"), None);
        assert_eq!(
            harness.vm.read_variable("ghost", Some("First"), "count"),
            None
        );
        assert_eq!(harness.vm.read_variable("ghost", None, "count"), None);
        assert!(
            harness
                .vm
                .machine()
                .world
                .forms
                .find(&identity("ghost"))
                .is_none()
        );
    }

    #[test]
    fn read_variable_sees_the_value_a_script_wrote() {
        let writer = script("Writer")
            .parent("ObjectReference")
            .variable("count", "Int", int(1))
            .function(func("OnInit").op(Opcode::Assign, [id("count"), int(7)]));
        let mut harness = Harness::new(Scripts::with_base_types().add(writer));
        harness.attach(REF, "Writer");
        assert_eq!(
            harness.vm.read_variable(REF, Some("Writer"), "count"),
            Some(1.0)
        );

        harness.run();

        assert_eq!(
            harness.vm.read_variable(REF, Some("Writer"), "count"),
            Some(7.0)
        );
    }
}
