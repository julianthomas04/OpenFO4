//! Script stacks, the per-instance locks and the budget-bounded run over the ready stacks.
//!
//! Locking follows "Threading Notes (Papyrus)": a stack holds the lock of the instance its top
//! frame runs in, so it releases its instance whenever it calls into another object and
//! re-acquires it on return. A latent native releases the lock for the wait. Waiting never holds a
//! lock, so stacks cannot deadlock.
//!
//! The public Creation Kit documentation of Papyrus threading ("Threading Notes (Papyrus)", wiki
//! snapshots of 2022-08-05 and of 2024-12-29 on the Fallout 4 mirror; "Category:Latent Functions",
//! snapshot of 2024-12-29) says that a thread making an external call potentially releases the lock
//! on its own script instance while the call runs, that a latent call such as `Utility.Wait` does
//! too, and that which calls are the exceptions is not predictable. This scheduler releases the lock
//! when the top frame belongs to another instance or to none (a scripted function of another
//! object, a global function) and when a stack suspends. A native that does not suspend runs inline
//! in the caller's frame and keeps it.
//!
//! ASSUMED: non-suspending natives keep the lock; calls on the caller's own self keep it (the page
//! shows this by example only); for members a script inherits from its native parent the page
//! contradicts itself. Waiters are served first come, first served (the page says both
//! "unpredictable" and "usually first in, first out").

use std::rc::Rc;
use std::time::{Duration, Instant};

use super::class::FunctionDef;
use super::code::Dest;
use super::effects::{HostView, QuestHost, ScriptEffect, SoundHost};
use super::events::Delivery;
#[cfg(test)]
use super::events::Handler;
use super::exec::Callee;
use super::machine::{ErrorKind, Machine};
use super::object::InstanceId;
use super::types::TypeRef;
use super::value::{self, Value};

/// A script stack. Ids are never reused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct StackId(pub(crate) u64);

/// Identifies a latent native call the host completes with [`super::ScriptVm::complete_latent`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LatentToken(pub(crate) u64);

/// How much work one run may do: charged once per executed instruction, and once per step of
/// scheduler work that executes none (popping a stack, which may find its instance locked).
pub trait Budget {
    /// Takes one instruction from the budget; `false` when it is spent.
    fn take(&mut self) -> bool;

    /// Takes one step from the budget; `false` when it is spent.
    fn take_step(&mut self) -> bool;
}

/// A fixed number of instructions; deterministic, for tests and tools.
#[derive(Debug, Clone)]
pub struct InstructionBudget {
    remaining: u64,
}

impl InstructionBudget {
    pub fn new(instructions: u64) -> Self {
        Self {
            remaining: instructions,
        }
    }
}

impl Budget for InstructionBudget {
    fn take(&mut self) -> bool {
        if self.remaining == 0 {
            return false;
        }
        self.remaining -= 1;
        true
    }

    /// Steps are free: a run stops at the instruction count alone, which keeps test runs
    /// deterministic. A spent budget takes no step either.
    fn take_step(&mut self) -> bool {
        self.remaining > 0
    }
}

/// Wall time from its creation. The clock is read every [`TimeBudget::CHECK_INTERVAL`]
/// instructions because reading it per instruction would cost more than most instructions, and
/// before every step, which costs more than an instruction and is not bounded by them. A run
/// therefore ends at most 63 instructions, or the one step or instruction under way, after the
/// deadline.
#[derive(Debug, Clone)]
pub struct TimeBudget {
    deadline: Instant,
    until_check: u32,
    spent: bool,
}

impl TimeBudget {
    const CHECK_INTERVAL: u32 = 64;

    pub fn new(duration: Duration) -> Self {
        Self::until(Instant::now() + duration)
    }

    /// Wall time until `deadline`, for work that started before the budget was made.
    pub fn until(deadline: Instant) -> Self {
        Self {
            deadline,
            until_check: 0,
            spent: false,
        }
    }
}

impl Budget for TimeBudget {
    fn take(&mut self) -> bool {
        if self.spent {
            return false;
        }
        if self.until_check == 0 {
            self.until_check = Self::CHECK_INTERVAL;
            self.spent = Instant::now() >= self.deadline;
        }
        self.until_check -= 1;
        !self.spent
    }

    fn take_step(&mut self) -> bool {
        if !self.spent {
            self.spent = Instant::now() >= self.deadline;
        }
        !self.spent
    }
}

impl StackState {
    pub(super) fn describe(&self) -> String {
        match self {
            Self::Ready => "ready to run".to_owned(),
            Self::WaitingForLock(_) => "waiting for the lock of an instance".to_owned(),
            Self::Sleeping { remaining } => format!("sleeping, {remaining:.2} s left"),
            Self::WaitingForHost(token) => format!("waiting for the engine (latent {})", token.0),
        }
    }
}

pub(crate) struct Stack {
    pub id: StackId,
    pub frames: Vec<Frame>,
    /// What the stack starts with once it holds the instance that needs.
    pub entry: Option<Entry>,
    /// The value of a finished call, written to the caller's `result_dest` once the stack holds
    /// the caller's instance again.
    pub result: Option<Value>,
    pub held: Option<InstanceId>,
    pub state: StackState,
    /// The instance whose `OnInit` this stack runs.
    pub init_of: Option<InstanceId>,
    /// Spawned by the game start by script means (see [`Machine::in_start_set`]).
    pub start: bool,
}

impl Stack {
    /// The instances its frames run in and the one its entry starts in.
    pub fn instances(&self) -> impl Iterator<Item = InstanceId> + '_ {
        self.frames
            .iter()
            .filter_map(|frame| frame.instance)
            .chain(self.entry.as_ref().and_then(Entry::instance))
    }
}

/// Who starts a stack from outside the machine: the engine, or the game start by script means.
/// The stacks of the game start keep the clock while a clock scope is set (see
/// [`super::ScriptVm::set_clock_scope`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Engine,
    GameStart,
}

impl Origin {
    pub(crate) fn is_game_start(self) -> bool {
        self == Self::GameStart
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum StackState {
    Ready,
    WaitingForLock(InstanceId),
    Sleeping { remaining: f32 },
    WaitingForHost(LatentToken),
}

pub(crate) enum Entry {
    /// An event, resolved in its instance.
    Event {
        instance: InstanceId,
        delivery: Delivery,
    },
    /// A function resolved already, called without a caller waiting.
    Call { callee: Callee, args: Vec<Value> },
}

impl Entry {
    /// The instance whose lock the entry needs.
    pub fn instance(&self) -> Option<InstanceId> {
        match self {
            Self::Event { instance, .. } => Some(*instance),
            Self::Call { callee, .. } => callee.instance,
        }
    }
}

pub(crate) struct Frame {
    pub function: Rc<FunctionDef>,
    /// The parameters followed by the locals.
    pub locals: Vec<Value>,
    pub pc: usize,
    /// The instance whose lock the frame needs; `None` for global functions and functions of
    /// native types called on forms without a script.
    pub instance: Option<InstanceId>,
    pub self_value: Value,
    /// Where the result of the call this frame is making goes.
    pub result_dest: Option<Dest>,
}

/// The host side of a run: what natives may ask and where their effects go.
pub(crate) struct RunContext<'a> {
    pub host: &'a dyn HostView,
    pub quests: &'a mut dyn QuestHost,
    pub sounds: &'a mut dyn SoundHost,
    pub effects: &'a mut Vec<ScriptEffect>,
}

/// Why driving a stack stopped.
pub(crate) enum Drive {
    Blocked,
    OutOfBudget,
    Finished,
    Killed(String),
}

/// What one instruction asks of the scheduler.
pub(crate) enum Step {
    Continue,
    Suspend(StackState),
}

/// An error that ends the stack that hit it.
#[derive(Debug)]
pub(crate) struct Fatal(pub String);

enum Acquire {
    Held,
    Queued,
    Gone,
}

impl Frame {
    pub fn script(
        function: Rc<FunctionDef>,
        instance: Option<InstanceId>,
        self_value: Value,
        mut args: Vec<Value>,
    ) -> Self {
        args.extend(
            function.local_types[args.len().min(function.local_types.len())..]
                .iter()
                .map(TypeRef::default_value),
        );
        Frame {
            function,
            locals: args,
            pc: 0,
            instance,
            self_value,
            result_dest: None,
        }
    }
}

impl Machine {
    /// Wakes due sleepers, fires due timers, then executes ready stacks until none is left or the
    /// budget is spent. Every pop is charged as a step, so stacks that find their instance locked
    /// cannot keep a run going past the budget. A stack stopped by the budget resumes at the same
    /// instruction next run.
    pub fn run(
        &mut self,
        dt: f32,
        budget: &mut dyn Budget,
        host: &dyn HostView,
        quests: &mut dyn QuestHost,
        sounds: &mut dyn SoundHost,
    ) -> Vec<ScriptEffect> {
        let mut effects = Vec::new();
        self.wake_sleepers(dt);
        self.advance_timers(dt);
        let mut context = RunContext {
            host,
            quests,
            sounds,
            effects: &mut effects,
        };
        while !self.ready.is_empty() && budget.take_step() {
            let Some(id) = self.ready.pop_front() else {
                break;
            };
            let Some(mut stack) = self.stacks.remove(&id) else {
                continue;
            };
            match self.drive(&mut stack, budget, &mut context) {
                Drive::Blocked => {
                    self.stacks.insert(id, stack);
                }
                Drive::OutOfBudget => {
                    self.stacks.insert(id, stack);
                    self.ready.push_back(id);
                    break;
                }
                Drive::Finished => self.retire(stack),
                Drive::Killed(reason) => {
                    self.report(
                        &stack,
                        ErrorKind::StackEnded,
                        &format!("the stack was ended: {reason}"),
                    );
                    self.retire(stack);
                }
            }
        }
        if let Some(disabled) = self.world.input_layers.take_change() {
            effects.push(ScriptEffect::SetDisabledControls(disabled));
        }
        effects
    }

    pub fn spawn_event(&mut self, instance: InstanceId, delivery: Delivery) -> StackId {
        let start = delivery.start;
        self.spawn(Entry::Event { instance, delivery }, start)
    }

    /// Starts `callee` with `args` (of the right number) on a stack of its own; `start` marks it
    /// as the game start's.
    pub fn spawn_call(&mut self, callee: Callee, args: Vec<Value>, start: bool) -> StackId {
        self.spawn(Entry::Call { callee, args }, start)
    }

    fn spawn(&mut self, entry: Entry, start: bool) -> StackId {
        let id = StackId(self.next_stack);
        self.next_stack += 1;
        self.stacks.insert(
            id,
            Stack {
                id,
                frames: Vec::new(),
                entry: Some(entry),
                result: None,
                held: None,
                state: StackState::Ready,
                init_of: None,
                start,
            },
        );
        self.ready.push_back(id);
        id
    }

    /// Completes a host latent; `false` when no stack waits on the token.
    pub fn complete_latent(&mut self, token: LatentToken, value: Value) -> bool {
        let Some((&id, stack)) = self
            .stacks
            .iter_mut()
            .find(|(_, stack)| stack.state == StackState::WaitingForHost(token))
        else {
            return false;
        };
        stack.result = Some(value);
        stack.state = StackState::Ready;
        self.ready.push_back(id);
        true
    }

    /// Ends a stack that is not running: it leaves every queue and gives up its lock, and a host
    /// latent call it waited on is reported as ended.
    pub fn kill(&mut self, id: StackId) {
        let Some(stack) = self.stacks.remove(&id) else {
            return;
        };
        if let StackState::WaitingForHost(token) = stack.state {
            self.ended_latents.push(token);
        }
        if let StackState::WaitingForLock(instance) = stack.state
            && let Some(instance) = self.world.instances.get_mut(instance)
        {
            instance.lock_waiters.retain(|waiter| *waiter != id);
        }
        self.ready.retain(|ready| *ready != id);
        self.retire(stack);
    }

    /// Hands back what a finished or ended stack held: its lock and its `OnInit` gate.
    fn retire(&mut self, mut stack: Stack) {
        self.release(&mut stack);
        if let Some(instance) = stack.init_of {
            self.complete_init(instance);
        }
        self.finished.push(stack.id);
        drop(stack);
        self.release_unreferenced_layers();
    }

    /// Whether the stack belongs to the game start: marked as spawned by it, or running or
    /// starting in an instance of a form of the clock scope (the instances `is_busy` counts).
    pub fn in_start_set(&self, stack: &Stack) -> bool {
        stack.start
            || self.clock_scope.as_ref().is_some_and(|scope| {
                stack.instances().any(|instance| {
                    self.world
                        .instances
                        .get(instance)
                        .is_some_and(|found| scope.contains(&found.form))
                })
            })
    }

    /// How many stacks of the game start sleep.
    #[cfg(test)]
    pub fn start_set_sleepers(&self) -> usize {
        self.stacks
            .values()
            .filter(|stack| matches!(stack.state, StackState::Sleeping { .. }))
            .filter(|stack| self.in_start_set(stack))
            .count()
    }

    /// Wakes the sleeping stacks whose wait is over, earliest first. While a clock scope is set
    /// only the stacks of the game start sleep on the clock; the others stand still, a wait of
    /// zero seconds included.
    fn wake_sleepers(&mut self, dt: f32) {
        let on_the_clock: Vec<StackId> = self
            .stacks
            .values()
            .filter(|stack| matches!(stack.state, StackState::Sleeping { .. }))
            .filter(|stack| self.clock_scope.is_none() || self.in_start_set(stack))
            .map(|stack| stack.id)
            .collect();
        let mut due = Vec::new();
        for id in on_the_clock {
            let stack = self.stacks.get_mut(&id).expect("a sleeper found above");
            if let StackState::Sleeping { remaining } = &mut stack.state {
                *remaining -= dt;
                if *remaining <= 0.0 {
                    due.push((*remaining, id));
                }
            }
        }
        due.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        for (_, id) in due {
            let stack = self.stacks.get_mut(&id).expect("a sleeper found above");
            stack.state = StackState::Ready;
            stack.result = Some(Value::None);
            self.ready.push_back(id);
        }
    }

    fn drive(
        &mut self,
        stack: &mut Stack,
        budget: &mut dyn Budget,
        context: &mut RunContext<'_>,
    ) -> Drive {
        loop {
            let needed = match (&stack.entry, stack.frames.last()) {
                (Some(entry), _) => entry.instance(),
                (None, Some(frame)) => frame.instance,
                (None, None) => return Drive::Finished,
            };
            match self.acquire(stack, needed) {
                Acquire::Held => {}
                Acquire::Queued => return Drive::Blocked,
                Acquire::Gone => {
                    if stack.entry.take().is_some() {
                        continue;
                    }
                    return Drive::Killed("the instance of the running function is gone".into());
                }
            }
            match stack.entry.take() {
                Some(Entry::Event { instance, delivery }) => {
                    self.enter_event(stack, instance, delivery);
                    continue;
                }
                Some(Entry::Call { callee, args }) => {
                    stack.frames.push(Frame::script(
                        callee.function,
                        callee.instance,
                        callee.self_value,
                        args,
                    ));
                    continue;
                }
                None => {}
            }
            if let Some(value) = stack.result.take()
                && let Err(Fatal(reason)) = self.deliver_result(stack, value)
            {
                return Drive::Killed(reason);
            }
            if !budget.take() {
                return Drive::OutOfBudget;
            }
            self.diagnostics.instructions += 1;
            match self.step(stack, context) {
                Ok(Step::Continue) => {}
                Ok(Step::Suspend(state)) => {
                    self.release(stack);
                    stack.state = state;
                    return Drive::Blocked;
                }
                Err(Fatal(reason)) => return Drive::Killed(reason),
            }
        }
    }

    fn acquire(&mut self, stack: &mut Stack, needed: Option<InstanceId>) -> Acquire {
        if stack.held == needed {
            return Acquire::Held;
        }
        self.release(stack);
        let Some(id) = needed else {
            return Acquire::Held;
        };
        let Some(instance) = self.world.instances.get_mut(id) else {
            return Acquire::Gone;
        };
        if instance.lock_owner.is_none() {
            instance.lock_owner = Some(stack.id);
            stack.held = Some(id);
            Acquire::Held
        } else {
            instance.lock_waiters.push_back(stack.id);
            stack.state = StackState::WaitingForLock(id);
            Acquire::Queued
        }
    }

    /// Gives up the stack's lock, handing it to the longest waiting stack.
    ///
    /// ASSUMED: waiters are served first come, first served.
    fn release(&mut self, stack: &mut Stack) {
        let Some(id) = stack.held.take() else {
            return;
        };
        let Some(instance) = self.world.instances.get_mut(id) else {
            return;
        };
        instance.lock_owner = None;
        while let Some(next) = instance.lock_waiters.pop_front() {
            if let Some(waiter) = self.stacks.get_mut(&next) {
                instance.lock_owner = Some(next);
                waiter.held = Some(id);
                waiter.state = StackState::Ready;
                self.ready.push_back(next);
                break;
            }
        }
    }

    /// Starts an event in its instance, resolved in the state the instance is in now that the
    /// stack holds it. An event without a handler is dropped silently.
    ///
    /// ASSUMED: the handler is resolved when the stack acquires the instance, not when the event
    /// is posted, so a handler that switches to a "busy" state turns away events queued behind it.
    fn enter_event(&mut self, stack: &mut Stack, target: InstanceId, delivery: Delivery) {
        let Some(instance) = self.world.instances.get(target) else {
            return;
        };
        let Delivery {
            event,
            handler,
            mut args,
            ..
        } = delivery;
        let Some(function) = handler
            .names(&event)
            .iter()
            .find_map(|name| instance.class.function(&instance.state, name))
            .cloned()
        else {
            return;
        };
        let problem = if function.is_native {
            Some((
                ErrorKind::NativeEventHandler,
                format!("the handler of event {event} is native"),
            ))
        } else if args.len() != function.params.len() {
            Some((
                ErrorKind::EventArgumentCount,
                format!(
                    "event {event} passes {} arguments, its handler takes {}",
                    args.len(),
                    function.params.len()
                ),
            ))
        } else {
            None
        };
        if let Some((kind, problem)) = problem {
            self.report(stack, kind, &problem);
            return;
        }
        #[cfg(test)]
        match handler {
            Handler::Own => {}
            Handler::Custom(_) => self.diagnostics.listener_handlers.custom += 1,
            Handler::Remote(_) => self.diagnostics.listener_handlers.remote += 1,
        }
        if handler.is_listener()
            && let (Some(sender), Some(declared)) = (args.first_mut(), function.params.first())
        {
            *sender = value::cast(sender, declared, &mut self.objects());
        }
        let self_value = self.instance_object(target);
        stack
            .frames
            .push(Frame::script(function, Some(target), self_value, args));
    }

    fn deliver_result(&mut self, stack: &mut Stack, value: Value) -> Result<(), Fatal> {
        let frame = stack.frames.last_mut().expect("a caller for a result");
        let Some(dest) = frame.result_dest.take() else {
            return Ok(());
        };
        self.write(stack, &dest, value)
    }

    /// Pops the top frame and passes its value to the caller, if the caller wants one.
    pub fn return_from_frame(stack: &mut Stack, value: Value) {
        stack.frames.pop();
        if stack
            .frames
            .last()
            .is_some_and(|caller| caller.result_dest.is_some())
        {
            stack.result = Some(value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Budget, LatentToken, StackState, TimeBudget};
    use crate::papyrus::natives::{NativeCall, NativeEntry, NativeError, NativeOutcome};
    use crate::papyrus::opcode::Opcode;
    use crate::papyrus::properties::parse_properties;
    use crate::papyrus::test_pex::{
        FunctionBuilder, ObjectBuilder, func, id, int, none, script, string,
    };
    use crate::papyrus::test_vm::{
        FunctionExt, Harness, REF, Scripts, harness, identity, traces, wait,
    };
    use crate::papyrus::value::Value;
    use crate::papyrus::vm::UnknownLatent;
    use std::time::Duration;

    /// `count += 1` until it reaches `times`: four instructions a round, then the final test,
    /// the exit jump and the implicit return.
    fn counting(times: i32) -> ObjectBuilder {
        script("T").variable("count", "Int", none()).function(
            func("OnInit")
                .local("go", "Bool")
                .op(Opcode::CmpLt, [id("go"), id("count"), int(times)])
                .op(Opcode::JmpF, [id("go"), int(3)])
                .op(Opcode::IAdd, [id("count"), id("count"), int(1)])
                .op(Opcode::Jmp, [int(-3)]),
        )
    }

    #[test]
    fn a_budget_that_ends_mid_loop_resumes_at_the_same_instruction() {
        let mut harness = harness([counting(10)]);
        harness.attach(REF, "T");

        harness.run_for(0.0, 10);
        assert_eq!(harness.variable(REF, "T", "count"), Value::Int(2));
        assert_eq!(harness.vm.stats().stacks_alive, 1);

        harness.run();
        assert_eq!(harness.variable(REF, "T", "count"), Value::Int(10));
        assert_eq!(harness.vm.stats().instructions_executed, 4 * 10 + 3);
    }

    /// Unlimited instructions, `steps` steps: what a clock that runs out during a flood of
    /// stacks waiting on a lock sees.
    struct StepLimit {
        steps: usize,
    }

    impl Budget for StepLimit {
        fn take(&mut self) -> bool {
            true
        }

        fn take_step(&mut self) -> bool {
            let left = self.steps > 0;
            self.steps = self.steps.saturating_sub(1);
            left
        }
    }

    #[test]
    fn a_run_pops_no_more_stacks_than_its_budget_has_steps() {
        let builder =
            script("T").function(func("OnActivate").trace(string("one")).trace(string("two")));
        let mut harness = harness([builder]);
        harness.attach(REF, "T");
        harness.run();
        for _ in 0..1_000 {
            harness.post("OnActivate", REF, &[]);
        }
        harness.run_for(0.0, 1);

        harness
            .vm
            .run_with_budget(0.0, &mut StepLimit { steps: 10 }, &harness.host);

        let waiting = harness
            .vm
            .machine()
            .stacks
            .values()
            .filter(|stack| matches!(stack.state, StackState::WaitingForLock(_)))
            .count();
        assert_eq!(
            waiting, 10,
            "the stack holding the lock was pushed back last"
        );
    }

    #[test]
    fn an_infinite_loop_never_exceeds_the_budget_and_others_still_run() {
        let looping = script("Loop").function(func("OnInit").op(Opcode::Jmp, [int(0)]));
        let healthy =
            script("Healthy")
                .variable("ran", "Bool", none())
                .function(func("OnInit").op(
                    Opcode::Assign,
                    [id("ran"), crate::papyrus::test_pex::boolean(true)],
                ));
        let mut harness = harness([looping, healthy]);
        harness.attach("loop", "Loop");
        harness.attach("healthy", "Healthy");

        harness.run_for(0.0, 50);
        assert_eq!(harness.vm.stats().instructions_executed, 50);

        harness.run_for(0.0, 50);
        assert_eq!(harness.vm.stats().instructions_executed, 100);
        assert_eq!(
            harness.variable("healthy", "Healthy", "ran"),
            Value::Bool(true)
        );
        assert_eq!(harness.vm.stats().stacks_alive, 1);
    }

    #[test]
    fn a_waiting_stack_lets_another_stack_into_its_instance() {
        let builder = script("T")
            .function(wait(func("OnActivate").trace(string("a1")), 1.0).trace(string("a2")))
            .function(func("OnOther").trace(string("b")));
        let mut harness = harness([builder]);
        harness.attach(REF, "T");
        harness.post("OnActivate", REF, &[]);
        harness.post("OnOther", REF, &[]);

        assert_eq!(traces(&harness.run()), ["a1", "b"]);
        assert_eq!(traces(&harness.run_for(1.0, 1000)), ["a2"]);
    }

    #[test]
    fn a_wait_resumes_once_enough_time_has_passed() {
        let builder = script("T").function(wait(func("OnActivate"), 2.0).trace(string("resumed")));
        let mut harness = harness([builder]);
        harness.attach(REF, "T");
        harness.post("OnActivate", REF, &[]);

        assert_eq!(traces(&harness.run()), Vec::<String>::new());
        assert_eq!(traces(&harness.run_for(1.5, 1000)), Vec::<String>::new());
        assert_eq!(traces(&harness.run_for(0.5, 1000)), ["resumed"]);
    }

    #[test]
    fn a_zero_wait_yields_until_the_next_run() {
        let builder = script("T")
            .function(wait(func("OnActivate").trace(string("before")), 0.0).trace(string("after")));
        let mut harness = harness([builder]);
        harness.attach(REF, "T");
        harness.post("OnActivate", REF, &[]);

        assert_eq!(traces(&harness.run()), ["before"]);
        assert_eq!(traces(&harness.run()), ["after"]);
    }

    /// Two scripts: `X` (on form `x`) whose `OnActivate` calls `Y.Slow` on form `y` through its
    /// property, and `Y` whose `Slow` waits a second.
    fn caller_and_slow_callee() -> Harness {
        let callee = script("Y")
            .parent("ObjectReference")
            .function(wait(func("Slow"), 1.0));
        let caller = script("X")
            .parent("ObjectReference")
            .variable("::Other_var", "Y", none())
            .auto_property("Other", "Y", "::Other_var")
            .function(
                func("OnActivate")
                    .trace(string("a1"))
                    .method("Slow", id("::Other_var"), "::nonevar", vec![])
                    .trace(string("a2")),
            )
            .function(func("OnOther").trace(string("b")));
        let mut harness = harness([callee, caller]);
        harness.attach("y", "Y");
        let other = parse_properties(
            r#"[{"name": "Other", "type": "object", "value": {"form_key": "y", "alias": -1}}]"#,
        )
        .unwrap();
        harness.attach_with("x", "X", &other);
        harness
    }

    #[test]
    fn a_call_into_another_object_releases_the_callers_instance() {
        let mut harness = caller_and_slow_callee();
        harness.post("OnActivate", "x", &[]);
        harness.post("OnOther", "x", &[]);

        assert_eq!(traces(&harness.run()), ["a1", "b"]);
        assert_eq!(traces(&harness.run_for(1.0, 1000)), ["a2"]);
    }

    /// Whether the instance of the object the native is called on has a stack holding its lock.
    fn lock_held(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
        let instance = call.self_instance()?;
        let held = call
            .world
            .instances
            .get(instance)
            .is_some_and(|found| found.lock_owner.is_some());
        Ok(NativeOutcome::Return(Value::Bool(held)))
    }

    const GAUGE: &[NativeEntry] = &[NativeEntry {
        script: "Sequencer",
        function: "LockHeld",
        call: lock_held,
    }];

    /// `f` followed by a trace of whether the lock of the instance `who` is held.
    fn report_lock(f: FunctionBuilder, who: &str) -> FunctionBuilder {
        f.ensure_local("held", "Bool")
            .method("LockHeld", id(who), "held", vec![])
            .trace(id("held"))
    }

    fn sequencer(run: FunctionBuilder) -> ObjectBuilder {
        script("Sequencer")
            .parent("ObjectReference")
            .variable("::Other_var", "Helper", none())
            .auto_property("Other", "Helper", "::Other_var")
            .function(func("LockHeld").native().returns("Bool"))
            .function(run)
    }

    /// The runs of `Run` on [`REF`], whose first report is its own function's: the lock is held
    /// there, and a native that does not suspend does not release it.
    fn reports_of_run(scripts: Scripts) -> Vec<String> {
        let mut harness = Harness::with_natives(scripts, GAUGE);
        harness.attach("helper", "Helper");
        let other = parse_properties(
            r#"[{"name": "Other", "type": "object", "value": {"form_key": "helper", "alias": -1}}]"#,
        )
        .unwrap();
        harness.attach_with(REF, "Sequencer", &other);
        harness.post("Run", REF, &[]);
        traces(&harness.run())
    }

    fn helper_with(function: FunctionBuilder) -> ObjectBuilder {
        script("Helper")
            .parent("ObjectReference")
            .function(function)
    }

    #[test]
    fn a_stack_in_a_global_function_does_not_hold_the_lock_of_the_instance_it_came_from() {
        let touch = report_lock(func("Touch").global().param("who", "Sequencer"), "who");
        let run = report_lock(func("Run"), "self").global_call(
            "Probe",
            "Touch",
            "::nonevar",
            vec![id("self")],
        );

        let reports = reports_of_run(
            Scripts::with_base_types()
                .add(script("Probe").function(touch))
                .add(helper_with(func("Unused")))
                .add(sequencer(run)),
        );

        assert_eq!(reports, ["True", "False"]);
    }

    #[test]
    fn a_stack_in_a_function_of_another_object_does_not_hold_the_lock_of_the_instance_it_came_from()
    {
        let report = report_lock(func("Report").param("who", "Sequencer"), "who");
        let run = report_lock(func("Run"), "self").method(
            "Report",
            id("::Other_var"),
            "::nonevar",
            vec![id("self")],
        );

        let reports = reports_of_run(
            Scripts::with_base_types()
                .add(helper_with(report))
                .add(sequencer(run)),
        );

        assert_eq!(reports, ["True", "False"]);
    }
    #[test]
    fn a_call_cycle_between_two_objects_completes() {
        let a = script("A")
            .parent("ObjectReference")
            .variable("::Other_var", "B", none())
            .auto_property("Other", "B", "::Other_var")
            .function(
                func("OnActivate")
                    .method("Bounce", id("::Other_var"), "::nonevar", vec![])
                    .trace(string("done")),
            )
            .function(func("Back").trace(string("back")));
        let b = script("B")
            .parent("ObjectReference")
            .variable("::Other_var", "A", none())
            .auto_property("Other", "A", "::Other_var")
            .function(func("Bounce").method("Back", id("::Other_var"), "::nonevar", vec![]));
        let mut harness = harness([a, b]);
        let to = |form: &str| {
            parse_properties(&format!(
                r#"[{{"name": "Other", "type": "object", "value": {{"form_key": "{form}", "alias": -1}}}}]"#
            ))
            .unwrap()
        };
        harness.attach_with("a", "A", &to("b"));
        harness.attach_with("b", "B", &to("a"));
        harness.post("OnActivate", "a", &[]);

        assert_eq!(traces(&harness.run()), ["back", "done"]);
        assert_eq!(harness.vm.stats().stacks_alive, 0);
    }

    #[test]
    fn detaching_during_a_wait_ends_the_waiting_stack() {
        let builder = script("T").function(wait(func("OnActivate"), 1.0).trace(string("after")));
        let mut harness = harness([builder]);
        harness.attach(REF, "T");
        harness.post("OnActivate", REF, &[]);
        harness.run();

        harness.vm.detach(&identity(REF));

        assert_eq!(traces(&harness.run_for(1.0, 1000)), Vec::<String>::new());
        let stats = harness.vm.stats();
        assert_eq!(
            (stats.stacks_alive, stats.instances, stats.errors),
            (0, 0, 0)
        );
    }

    #[test]
    fn detaching_the_callee_ends_the_callers_stack_and_frees_the_caller() {
        let mut harness = caller_and_slow_callee();
        harness.post("OnActivate", "x", &[]);
        harness.run();

        harness.vm.detach(&identity("y"));
        harness.post("OnOther", "x", &[]);

        assert_eq!(traces(&harness.run_for(1.0, 1000)), ["b"]);
        assert_eq!(harness.vm.stats().stacks_alive, 0);
    }

    /// `OnActivate` takes `nops` instructions; the other events trace their names.
    fn busy_instance(first: FunctionBuilder) -> Harness {
        let builder = script("T")
            .function(first)
            .function(func("OnB").trace(string("b")))
            .function(func("OnC").trace(string("c")));
        let mut harness = harness([builder]);
        harness.attach(REF, "T");
        harness.run();
        harness
    }

    #[test]
    fn a_dying_stack_releases_its_instance() {
        let first = func("OnActivate")
            .op(Opcode::Nop, [])
            .op(Opcode::Nop, [])
            .op(Opcode::Assign, [id("::nonevar"), id("ghost")]);
        let mut harness = busy_instance(first);
        harness.post("OnActivate", REF, &[]);
        harness.post("OnB", REF, &[]);
        harness.run_for(0.0, 2);

        assert_eq!(traces(&harness.run()), ["b"]);
        assert_eq!(harness.vm.stats().errors, 1);
        assert_eq!(harness.vm.stats().stacks_alive, 0);
    }

    #[test]
    fn stacks_waiting_for_an_instance_are_served_in_arrival_order() {
        let first = func("OnActivate")
            .op(Opcode::Nop, [])
            .op(Opcode::Nop, [])
            .op(Opcode::Nop, []);
        let mut harness = busy_instance(first);
        harness.post("OnActivate", REF, &[]);
        harness.post("OnB", REF, &[]);
        harness.post("OnC", REF, &[]);
        harness.run_for(0.0, 2);

        assert_eq!(traces(&harness.run()), ["b", "c"]);
    }

    #[allow(
        clippy::unnecessary_wraps,
        reason = "every native has the signature of the native table"
    )]
    fn fetch(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
        Ok(NativeOutcome::Host(call.latent_token))
    }

    const LATENT: &[NativeEntry] = &[NativeEntry {
        script: "Latent",
        function: "Fetch",
        call: fetch,
    }];

    #[test]
    fn a_host_latent_resumes_with_the_value_the_host_completes_it_with() {
        let latent = script("Latent").function(func("Fetch").native().global().returns("Int"));
        let user = script("T").function(
            func("OnActivate")
                .local("got", "Int")
                .global_call("Latent", "Fetch", "got", vec![])
                .trace(id("got")),
        );
        let mut harness =
            Harness::with_natives(Scripts::with_base_types().add(latent).add(user), LATENT);
        harness.attach(REF, "T");
        harness.post("OnActivate", REF, &[]);
        assert_eq!(traces(&harness.run()), Vec::<String>::new());

        assert_eq!(
            harness.vm.complete_latent(LatentToken(0), Value::Int(5)),
            Ok(())
        );

        assert_eq!(traces(&harness.run()), ["5"]);
        assert_eq!(
            harness.vm.complete_latent(LatentToken(0), Value::Int(5)),
            Err(UnknownLatent(LatentToken(0)))
        );
    }

    fn latent_script() -> crate::papyrus::test_pex::ObjectBuilder {
        script("Latent").function(func("Fetch").native().global().returns("Int"))
    }

    #[test]
    fn detaching_a_stack_that_waits_on_a_host_latent_reports_the_latent_ended_once() {
        let user = script("T").function(func("OnActivate").local("got", "Int").global_call(
            "Latent",
            "Fetch",
            "got",
            vec![],
        ));
        let mut harness = Harness::with_natives(
            Scripts::with_base_types().add(latent_script()).add(user),
            LATENT,
        );
        harness.attach(REF, "T");
        harness.post("OnActivate", REF, &[]);
        harness.run();
        assert_eq!(harness.vm.take_ended_latents(), [], "it still waits");

        harness.vm.detach(&identity(REF));

        assert_eq!(harness.vm.take_ended_latents(), [LatentToken(0)]);
        assert_eq!(harness.vm.take_ended_latents(), []);
        assert_eq!(
            harness.vm.complete_latent(LatentToken(0), Value::Int(5)),
            Err(UnknownLatent(LatentToken(0)))
        );
    }

    #[test]
    fn detaching_the_object_of_a_callee_that_waits_on_a_host_latent_reports_the_latent_ended() {
        let callee = script("Y").parent("ObjectReference").function(
            func("Slow")
                .local("got", "Int")
                .global_call("Latent", "Fetch", "got", vec![]),
        );
        let caller = script("X")
            .parent("ObjectReference")
            .variable("::Other_var", "Y", none())
            .auto_property("Other", "Y", "::Other_var")
            .function(func("OnActivate").method("Slow", id("::Other_var"), "::nonevar", vec![]));
        let mut harness = Harness::with_natives(
            Scripts::with_base_types()
                .add(latent_script())
                .add(callee)
                .add(caller),
            LATENT,
        );
        harness.attach("y", "Y");
        let other = parse_properties(
            r#"[{"name": "Other", "type": "object", "value": {"form_key": "y", "alias": -1}}]"#,
        )
        .unwrap();
        harness.attach_with("x", "X", &other);
        harness.post("OnActivate", "x", &[]);
        harness.run();

        harness.vm.detach(&identity("y"));

        assert_eq!(harness.vm.take_ended_latents(), [LatentToken(0)]);
        assert_eq!(harness.vm.stats().stacks_alive, 0);
    }

    #[test]
    fn a_stack_the_host_completed_before_its_object_was_detached_reports_nothing() {
        let user = script("T").function(func("OnActivate").local("got", "Int").global_call(
            "Latent",
            "Fetch",
            "got",
            vec![],
        ));
        let mut harness = Harness::with_natives(
            Scripts::with_base_types().add(latent_script()).add(user),
            LATENT,
        );
        harness.attach(REF, "T");
        harness.post("OnActivate", REF, &[]);
        harness.run();
        harness
            .vm
            .complete_latent(LatentToken(0), Value::Int(5))
            .unwrap();

        harness.vm.detach(&identity(REF));

        assert_eq!(harness.vm.take_ended_latents(), []);
    }

    #[test]
    fn a_spent_time_budget_runs_nothing_and_an_ample_one_runs_everything() {
        use crate::papyrus::scheduler::Budget;
        assert!(!TimeBudget::new(Duration::ZERO).take());

        let mut harness = harness([script("T").function(func("OnInit").trace(string("ran")))]);
        harness.attach(REF, "T");
        let effects = harness
            .vm
            .run(0.0, Duration::from_secs(3600), &harness.host);
        assert_eq!(traces(&effects), ["ran"]);
    }
}
