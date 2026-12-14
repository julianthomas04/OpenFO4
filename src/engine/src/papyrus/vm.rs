//! [`ScriptVm`], the public face of the virtual machine: events in, effects out.

use std::collections::BTreeMap;
use std::time::Duration;

use crate::random::RandomSource;

use super::effects::{HostForm, HostIdentity, HostView, ScriptEffect};
use super::library::{Library, LoadError, ScriptOutline, ScriptSource};
use super::machine::Machine;
use super::name::Name;
use super::natives::NativeTable;
use super::properties::PropertyInput;
use super::scheduler::{Budget, LatentToken, TimeBudget};
use super::value::Value;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("no script waits on the latent token {0:?}")]
pub struct UnknownLatent(pub LatentToken);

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
        self.machine.world.forms.register(form);
    }

    /// The form as an object value, for event arguments.
    pub fn form_value(&mut self, form: &HostForm) -> Value {
        self.machine.world.host_object(form)
    }

    /// Attaches an instance of `script` to the form; its `OnInit` runs in the next run.
    pub fn attach(
        &mut self,
        form: &HostForm,
        script: &str,
        properties: &[PropertyInput],
    ) -> Result<(), AttachError> {
        let handle = self.machine.world.forms.register(form);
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

    /// Sends an event to every script attached to the form, then to every script registered for
    /// it as a remote event (see [`ScriptVm::take_listen_changes`]); a form neither has ignores
    /// it, as does a form the machine never saw.
    pub fn post_event(&mut self, event: &str, target: &HostIdentity, args: &[Value]) {
        if let Some(handle) = self.machine.world.forms.find(target) {
            self.machine.post_event(handle, &Name::new(event), args);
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

    pub fn run_with_budget(
        &mut self,
        dt: f32,
        budget: &mut dyn Budget,
        host: &dyn HostView,
    ) -> Vec<ScriptEffect> {
        self.machine.run(dt, budget, host)
    }

    pub fn stats(&self) -> VmStats {
        let diagnostics = &self.machine.diagnostics;
        VmStats {
            stacks_alive: self.machine.stacks.len(),
            instances: self.machine.world.instances.len(),
            instructions_executed: diagnostics.instructions,
            errors: diagnostics.errors,
            unbound_natives: diagnostics.unbound_natives_by_name(),
        }
    }

    #[cfg(test)]
    pub(crate) fn machine(&self) -> &Machine {
        &self.machine
    }
}

#[cfg(test)]
mod tests {
    use crate::papyrus::effects::ScriptEffect;
    use crate::papyrus::library::LoadError;
    use crate::papyrus::properties::parse_properties;
    use crate::papyrus::test_pex::{func, int, none, script, string};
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
}
