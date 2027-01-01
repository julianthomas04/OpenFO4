//! What a furniture's behavior graph says about entering it, read from the converted file alone:
//! the event that enters it and whether the actor can be put in and get out again. Nothing is
//! typed per furniture; a graph the rule cannot read is refused by name before anyone moves.
//!
//! The rule is a static classifier and the engine's blend is dynamic. It compiles the graph as
//! the engine does, without a swap, and reads the compiled graph with the engine's own functions
//! (`CompiledBehavior::entered_path`): from the root through single-child generators, resolved
//! behaviour references and each state machine's start state. It looks for the machine that owns
//! the entry: one with a global wildcard that enters its start state. Of the owner's candidates
//! the one whose transition takes no time is the entry event, because the engine applies a fade
//! only when the duration is above zero. What the walk ends on, what each machine on it holds and
//! whether one takes the exit event are the compiled graph's answers, for the machines of every
//! graph the walk passes.

use std::sync::Arc;

pub use crate::anim::behavior::ClipBindFault;
use crate::anim::behavior::format::{BehaviorFile, PlaybackMode};
use crate::anim::behavior::{
    BehaviorResolver, ClipSource, CompileError, CompiledBehavior, EffectFacts, EnteredMachine,
    EnteredPath, MachineFacts, MachineStart, PathEnd, StateFacts, TransitionFacts,
    compile_with_identity,
};
use crate::anim::skeleton::Skeleton;

const STATE_MACHINE: &str = "hkbStateMachine";

/// What an entry names: the event that enters the furniture, and the clip its entered state plays
/// when that state ends by itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FurnitureEntry {
    pub event: Arc<str>,
    /// The raw animation name of the single-play clip the entered state descends to, whether or
    /// not an exit also admits the entry; `None` for an entered state that loops or plays no clip.
    pub entered_clip: Option<Arc<str>>,
}

/// Why a furniture graph names no entry.
#[derive(Debug, thiserror::Error)]
pub enum EntryRefusal {
    #[error("a state machine on the way picks its start state by a selector or a mode")]
    StartStateFromSelector,
    #[error("a state machine on the way names a start state it does not have")]
    StartStateUnknown,
    #[error("a state machine on the way has no states")]
    NoStartState,
    #[error(
        "no state machine on the way has a global wildcard transition into its start state; the way ends at {ended_at}"
    )]
    NoOwningMachine { ended_at: String },
    #[error("a wildcard transition into the start state is malformed: {what}")]
    MalformedCandidate { what: MalformedCandidate },
    #[error("none of the entry events takes no time")]
    NoInstantCandidate,
    #[error("several entry events take no time: {events:?}")]
    SeveralInstantCandidates { events: Vec<Arc<str>> },
    #[error(
        "the entered state never ends (its clip plays in {generator_mode:?} mode) and takes no exit transition"
    )]
    EntryNeverEnds { generator_mode: PlaybackMode },
    #[error(
        "the entered state ends in a {class}, which is no clip the rule can follow, and takes no exit transition"
    )]
    EntryLeafNotAClip { class: String },
    #[error(
        "its behaviour graph holds a wildcard transition with neither the global nor the local flag, so no entry is derived"
    )]
    WildcardWithoutGlobalFlag,
    #[error(
        "a state machine on the way holds a wildcard transition with only the local flag on the entry event"
    )]
    LocalOnlyWildcardOnEntryEvent,
    #[error("a state machine on the way does not decode: {error}")]
    MachineFailsToDecode { error: String },
    #[error("the behaviour graph '{graph}' cannot be loaded")]
    GraphNotLoaded { graph: String },
    #[error("the behaviour graph does not compile: {error}")]
    GraphDoesNotCompile { error: Box<CompileError> },
    #[error("no furniture subgraph applies to the actor: {cause}")]
    NoFurnitureSubgraph { cause: String },
    #[error("the entered clip '{animation}' cannot be bound: {cause}")]
    EntryClipNotBound {
        animation: String,
        cause: ClipBindFault,
    },
    #[error("the entered clip '{animation}' plays at speed {speed} and never ends")]
    EntryClipSpeedNotPositive { animation: String, speed: f32 },
    #[error("the player is not animated")]
    PlayerNotAnimated,
}

/// What is wrong with a wildcard transition that would enter the start state.
#[derive(Debug, thiserror::Error)]
pub enum MalformedCandidate {
    #[error("its event {0} is outside the graph's events")]
    EventOutsideTheEvents(i32),
    #[error("it has no transition effect")]
    NoEffect,
    #[error("its transition effect is a {class}, not a blending transition effect")]
    EffectIsNotBlending { class: String },
    #[error("its transition effect does not decode")]
    EffectFailsToDecode,
}

/// The event that enters the furniture `file` describes, or the reason there is none. `exit_event`
/// is the event the engine sends to leave: an entered state that never ends by itself is admitted
/// only when a state machine on the way takes that event without a condition. `skeleton` and
/// `resolver` are what the engine compiles the graph with.
pub fn entry_of(
    file: &BehaviorFile,
    exit_event: &str,
    skeleton: &Skeleton,
    resolver: &mut dyn BehaviorResolver,
) -> Result<FurnitureEntry, EntryRefusal> {
    let identity = resolver.identity(None, &file.file);
    entry_in(
        &compile_furniture(file, identity, skeleton, resolver)?,
        exit_event,
    )
}

/// The graph of the furniture `file`, compiled as the engine compiles it, without a swap.
pub fn compile_furniture(
    file: &BehaviorFile,
    identity: String,
    skeleton: &Skeleton,
    resolver: &mut dyn BehaviorResolver,
) -> Result<CompiledBehavior, EntryRefusal> {
    compile_with_identity(file, identity, None, None, skeleton, resolver).map_err(|error| {
        EntryRefusal::GraphDoesNotCompile {
            error: Box::new(error),
        }
    })
}

/// [`entry_of`] for a graph that is already compiled.
pub fn entry_in(
    compiled: &CompiledBehavior,
    exit_event: &str,
) -> Result<FurnitureEntry, EntryRefusal> {
    let path = compiled.entered_path(compiled.root());
    for machine in &path.machines {
        followed_start(machine.start)?;
    }
    let machines = path
        .machines
        .iter()
        .map(|entered| Machine::of(compiled, entered))
        .collect::<Result<Vec<_>, _>>()?;
    let owner = owner_among(&machines).ok_or_else(|| no_owner(compiled, &path))??;
    let event = owner.entry_event(compiled)?;
    for machine in &machines {
        machine.refuse_a_local_only_wildcard_on(&event)?;
    }
    match path.end {
        PathEnd::Clip(clip) => {
            let facts = compiled.clip_facts(clip);
            let (mode, animation) = facts.map_or((PlaybackMode::SinglePlay, None), |facts| {
                (facts.mode, facts.animation)
            });
            if mode == PlaybackMode::SinglePlay {
                return Ok(FurnitureEntry {
                    event,
                    entered_clip: animation.map(Arc::from),
                });
            }
            admitted_by_an_exit(compiled, &path, exit_event, event).ok_or(
                EntryRefusal::EntryNeverEnds {
                    generator_mode: mode,
                },
            )
        }
        end => admitted_by_an_exit(compiled, &path, exit_event, event)
            .ok_or_else(|| refusal_of_an_end(compiled, end)),
    }
}

/// Whether the single-play clip the entered state ends in can play: its animation binds the way
/// the graph's clip generators bind theirs, and the clip moves forwards, which is what lets it
/// end. A graph whose entered state plays no single-play clip has nothing to check.
pub fn check_entered_clip(
    compiled: &CompiledBehavior,
    clips: &mut dyn ClipSource,
) -> Result<(), EntryRefusal> {
    let Some(clip) = compiled.clip_behind(compiled.root()) else {
        return Ok(());
    };
    let Some(facts) = compiled.clip_facts(clip) else {
        return Ok(());
    };
    if facts.mode != PlaybackMode::SinglePlay {
        return Ok(());
    }
    let animation = facts.animation.clone().unwrap_or_default();
    let bound = compiled
        .bind_clip(facts.animation.as_deref(), clips)
        .map_err(|cause| EntryRefusal::EntryClipNotBound {
            animation: animation.clone(),
            cause,
        })?;
    if compiled.plays_forwards(clip, &bound) {
        Ok(())
    } else {
        Err(EntryRefusal::EntryClipSpeedNotPositive {
            animation,
            speed: facts.speed,
        })
    }
}

/// The entry with no clip to check, when a state machine on the way takes `exit_event`.
fn admitted_by_an_exit(
    compiled: &CompiledBehavior,
    path: &EnteredPath,
    exit_event: &str,
    event: Arc<str>,
) -> Option<FurnitureEntry> {
    path.machines
        .iter()
        .any(|machine| compiled.takes_event_without_condition(machine.node, exit_event))
        .then_some(FurnitureEntry {
            event,
            entered_clip: None,
        })
}

/// Why an entered path that ends on `end` plays no clip.
fn refusal_of_an_end(compiled: &CompiledBehavior, end: PathEnd) -> EntryRefusal {
    EntryRefusal::EntryLeafNotAClip {
        class: class_ending(compiled, end),
    }
}

fn class_ending(compiled: &CompiledBehavior, end: PathEnd) -> String {
    match end {
        PathEnd::Clip(node)
        | PathEnd::NoGenerator(node)
        | PathEnd::NotFollowed(node)
        | PathEnd::StartNotFollowed(node) => compiled.class_of(node).to_owned(),
        PathEnd::Loop => "a loop in the graph".to_owned(),
    }
}

/// The index of the start state of a machine on the path, or the reason it is not followed:
/// start data the engine ignores or draws from, and an id that names no state, are named
/// refusals.
fn followed_start(start: MachineStart) -> Result<usize, EntryRefusal> {
    match start {
        MachineStart::At(index) => Ok(index),
        MachineStart::Ignored(_) | MachineStart::Drawn => Err(EntryRefusal::StartStateFromSelector),
        MachineStart::UnknownId(_) => Err(EntryRefusal::StartStateUnknown),
        MachineStart::NoStates => Err(EntryRefusal::NoStartState),
    }
}

/// The first of `machines` that owns the entry, after each machine up to it passed the check for
/// a wildcard with neither flag.
fn owner_among(machines: &[Machine]) -> Option<Result<&Machine, EntryRefusal>> {
    for machine in machines {
        if let Err(refusal) = machine.refuse_a_wildcard_without_a_global_flag() {
            return Some(Err(refusal));
        }
        if machine.has_candidates() {
            return Some(Ok(machine));
        }
    }
    None
}

/// Why no machine on the path owns the entry.
fn no_owner(compiled: &CompiledBehavior, path: &EnteredPath) -> EntryRefusal {
    match path.end {
        PathEnd::NotFollowed(node) if compiled.class_of(node) == STATE_MACHINE => {
            EntryRefusal::MachineFailsToDecode {
                error: compiled
                    .issue_with(node)
                    .unwrap_or_else(|| "the compiler reported nothing".to_owned()),
            }
        }
        end => EntryRefusal::NoOwningMachine {
            ended_at: class_ending(compiled, end),
        },
    }
}

/// A state machine on the path with its states read.
struct Machine {
    facts: MachineFacts,
}

impl Machine {
    /// The machine `entered` of the entered path, in the state the engine starts it in.
    fn of(compiled: &CompiledBehavior, entered: &EnteredMachine) -> Result<Self, EntryRefusal> {
        let start = followed_start(entered.start)?;
        compiled
            .machine_facts(entered.node, start)
            .map(|facts| Self { facts })
            .ok_or_else(|| EntryRefusal::MachineFailsToDecode {
                error: compiled
                    .issue_with(entered.node)
                    .unwrap_or_else(|| "a state of the machine is not read".to_owned()),
            })
    }

    fn entered_state(&self) -> &StateFacts {
        &self.facts.states[self.facts.start]
    }

    /// The wildcards the engine keeps: those aimed at an enabled state.
    fn kept_wildcards(&self) -> impl Iterator<Item = &TransitionFacts> {
        self.facts
            .wildcards
            .iter()
            .filter(|wildcard| wildcard.aims_at_an_enabled_state)
    }

    /// A wildcard the engine would act on that carries neither wildcard flag: the count of real
    /// graphs never looked at such machines, so nothing is entered through one.
    fn refuse_a_wildcard_without_a_global_flag(&self) -> Result<(), EntryRefusal> {
        let carries_no_flag = self
            .kept_wildcards()
            .any(|wildcard| !wildcard.global_wildcard && !wildcard.local_wildcard);
        if carries_no_flag {
            Err(EntryRefusal::WildcardWithoutGlobalFlag)
        } else {
            Ok(())
        }
    }

    /// A wildcard that carries only the local flag and is taken on the entry event: the engine's
    /// candidate selection reads the flag, and this is the one place the rule does not follow it.
    /// The machine is in its start state when the entry event arrives, so a wildcard aimed at that
    /// state without the self flag is dropped by the engine and does not count.
    fn refuse_a_local_only_wildcard_on(&self, entry_event: &str) -> Result<(), EntryRefusal> {
        let entered_id = self.entered_state().state_id;
        let found = self.kept_wildcards().any(|wildcard| {
            wildcard.local_wildcard
                && !wildcard.global_wildcard
                && wildcard.event.as_deref() == Some(entry_event)
                && (wildcard.to_state_id != entered_id || wildcard.allows_self_from_wildcard)
        });
        if found {
            Err(EntryRefusal::LocalOnlyWildcardOnEntryEvent)
        } else {
            Ok(())
        }
    }

    /// The wildcards that could enter the machine: global, with the self flag, no condition, an
    /// event, and an enabled start state as the target.
    fn candidates(&self) -> impl Iterator<Item = &TransitionFacts> {
        let entered_id = self.entered_state().state_id;
        self.kept_wildcards().filter(move |wildcard| {
            wildcard.global_wildcard
                && wildcard.allows_self_from_wildcard
                && wildcard.needs_no_condition
                && wildcard.raw_event_id >= 0
                && wildcard.to_state_id == entered_id
        })
    }

    fn has_candidates(&self) -> bool {
        self.candidates().next().is_some()
    }

    /// The engine tries the start state's own transitions before the wildcards, so a candidate
    /// event the start state takes itself never reaches the wildcard.
    fn is_shadowed(&self, candidate: &TransitionFacts) -> bool {
        self.entered_state()
            .transitions
            .iter()
            .any(|own| own.raw_event_id == candidate.raw_event_id && own.aims_at_an_enabled_state)
    }

    /// The one candidate whose transition takes no time.
    fn entry_event(&self, compiled: &CompiledBehavior) -> Result<Arc<str>, EntryRefusal> {
        let mut instant = Vec::new();
        for candidate in self.candidates() {
            let event = event_named_by(candidate)?;
            let duration = effect_duration(compiled, candidate)?;
            if !self.is_shadowed(candidate) && duration <= 0.0 {
                instant.push(event);
            }
        }
        match instant.len() {
            0 => Err(EntryRefusal::NoInstantCandidate),
            1 => Ok(instant.remove(0)),
            _ => Err(EntryRefusal::SeveralInstantCandidates { events: instant }),
        }
    }
}

fn malformed(what: MalformedCandidate) -> EntryRefusal {
    EntryRefusal::MalformedCandidate { what }
}

fn event_named_by(candidate: &TransitionFacts) -> Result<Arc<str>, EntryRefusal> {
    candidate.event.as_deref().map(Arc::from).ok_or_else(|| {
        malformed(MalformedCandidate::EventOutsideTheEvents(
            candidate.raw_event_id,
        ))
    })
}

fn effect_duration(
    compiled: &CompiledBehavior,
    candidate: &TransitionFacts,
) -> Result<f32, EntryRefusal> {
    let effect = candidate
        .effect
        .ok_or_else(|| malformed(MalformedCandidate::NoEffect))?;
    match compiled.effect_facts(effect) {
        EffectFacts::Blending { seconds } => Ok(seconds),
        EffectFacts::NotBlending { class } => {
            Err(malformed(MalformedCandidate::EffectIsNotBlending { class }))
        }
        EffectFacts::Unreadable => Err(malformed(MalformedCandidate::EffectFailsToDecode)),
    }
}
