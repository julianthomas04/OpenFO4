//! Fixtures for the virtual machine tests: an in-memory script source with the native type
//! scripts, a fake host, and a harness that attaches, runs and observes.

use std::collections::{HashMap, HashSet};

use crate::random::RandomSource;
use crate::random::test_support::ScriptedRandom;

use super::effects::{HostForm, HostIdentity, HostView, ScriptEffect};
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
            .function(native("Is3DLoaded").returns("Bool"))
            .function(native("SetDestroyed").param("abDestroyed", "Bool"))
            .function(native("IsDestroyed").returns("Bool"))
            .function(native("SetOpen").param("abOpen", "Bool"))
            .function(native("GetCurrentLocation").returns("Location")),
        script("Actor")
            .parent("ObjectReference")
            .function(native("IsInCombat").returns("Bool")),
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
        script("Game").function(native("GetPlayer").global().returns("Actor")),
    ]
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
    pub destroyed: HashSet<String>,
    /// By (form key, keyword key).
    pub linked: HashMap<(String, Option<String>), HostForm>,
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
}

pub struct Harness {
    pub vm: ScriptVm,
    pub host: FakeHost,
}

impl Harness {
    pub fn new(scripts: Scripts) -> Self {
        Self::with_random(scripts, ScriptedRandom::silent())
    }

    pub fn with_random(scripts: Scripts, random: impl RandomSource + 'static) -> Self {
        Self {
            vm: ScriptVm::new(scripts.source(), Box::new(random)),
            host: FakeHost::default(),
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
        self.vm
            .run_with_budget(dt, &mut InstructionBudget::new(instructions), &self.host)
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
