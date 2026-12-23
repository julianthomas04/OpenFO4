//! The scripts the data attaches to quests and aliases, and the pass that attaches them once the
//! quest system lists its quests and aliases.

use std::collections::{HashMap, VecDeque};

use super::quests::{object_form, resolve_properties};
use crate::assets::db::scripts::{AttachedScript, QuestAttachment};
use crate::papyrus::{Budget, HostForm, HostIdentity, LOG_TARGET, ScriptVm};
use crate::sim::{AliasKey, QuestKey, ScriptObject, SimWorld};

const QUEST_OWNER: &str = "quest";
const ALIAS_OWNER: &str = "alias";
/// The scripts of a quest's stage fragments: attached to the quest form, as the record does.
const FRAGMENT_OWNER: &str = "fragment";

/// The scripts of every quest and alias by the object's host key: the quest's form key, or the
/// alias key (`<quest>#alias<id>`). A quest's own scripts come before its fragment scripts.
#[derive(Default)]
pub(crate) struct QuestScripts {
    by_object: HashMap<String, Vec<AttachedScript>>,
}

impl QuestScripts {
    pub(crate) fn from_attachments(attachments: Vec<QuestAttachment>) -> Self {
        let (fragments, own): (Vec<_>, Vec<_>) = attachments
            .into_iter()
            .partition(|attachment| attachment.kind == FRAGMENT_OWNER);
        let mut by_object: HashMap<String, Vec<AttachedScript>> = HashMap::new();
        for attachment in own.into_iter().chain(fragments) {
            let Some(key) = object_key(&attachment) else {
                tracing::warn!(
                    target: LOG_TARGET,
                    "the {} script {} of {} names no quest or alias and is not attached",
                    attachment.kind,
                    attachment.script,
                    attachment.owner
                );
                continue;
            };
            by_object.entry(key).or_default().push(AttachedScript {
                name: attachment.script,
                properties: attachment.properties,
            });
        }
        Self { by_object }
    }

    pub(super) fn of(&self, host_key: &str) -> &[AttachedScript] {
        self.by_object.get(host_key).map_or(&[], Vec::as_slice)
    }
}

fn object_key(attachment: &QuestAttachment) -> Option<String> {
    match attachment.kind.as_str() {
        QUEST_OWNER | FRAGMENT_OWNER => Some(attachment.owner.clone()),
        ALIAS_OWNER => {
            let alias_id = u32::try_from(attachment.alias_id?).ok()?;
            let quest = QuestKey::new(attachment.owner.as_str());
            Some(AliasKey::new(quest, alias_id).to_string())
        }
        _ => None,
    }
}

/// How long the pass waits for the `OnInit` of the attached scripts, in game seconds, before it
/// lets the quest system read their variables anyway. ASSUMED: the original begins the game
/// whatever its scripts still run, so a script that waits for good must not hold the new game;
/// the value is a guess, long enough for an `OnInit` that waits a few seconds. A watchdog choice
/// reuses it: the period of the report that names a new game not released yet.
pub(super) const INIT_PATIENCE: f32 = 30.0;

/// The target of the debug lines that list every waiting object of a report, one per line. The
/// default log filter keeps it at info level (`platform::logging::DEFAULT_LOG_FILTER`).
pub(super) const WAITER_LINES_TARGET: &str = "openfo4::papyrus::stall_waiters";

/// How many waiting objects a report line names; the rest is a count, and the debug log lists
/// every one on a line of its own. Chosen, not measured.
pub(super) const NAMED_WAITERS: usize = 3;

/// `entries` for a report line: the first `NAMED_WAITERS` of them, then how many more there are.
pub(super) fn first_named(entries: &[String]) -> String {
    let named = &entries[..entries.len().min(NAMED_WAITERS)];
    match entries.len() - named.len() {
        0 => named.join(", "),
        rest => format!("{}, and {rest} more", named.join(", ")),
    }
}

enum Progress {
    /// The quest system's listing is not taken yet.
    Waiting,
    /// The quests and aliases whose forms and scripts are not attached yet, in listing order.
    Running(VecDeque<ScriptObject>),
    /// Every object has its scripts; their `OnInit` may still wait or run. Holds the game seconds
    /// waited for it so far.
    Attached { waited: f32 },
    /// No attached object has work left: nothing reads an uninitialised script.
    Initialised,
    /// The patience ran out while attached objects still had work: the game begins anyway.
    GaveUp,
}

/// Makes a form of every quest and alias the quest system lists and attaches their scripts, a
/// script object at a time within the frame's budget. The quest system may start evaluating
/// conditions that read the scripts' variables once the instances exist and their `OnInit` ran
/// (see [`Self::is_done`]).
pub(super) struct QuestAttachPass {
    scripts: QuestScripts,
    progress: Progress,
    /// The objects that got at least one script, whose `OnInit` the pass waits for.
    scripted: Vec<HostIdentity>,
}

impl QuestAttachPass {
    pub(super) fn new(scripts: QuestScripts) -> Self {
        Self {
            scripts,
            progress: Progress::Waiting,
            scripted: Vec::new(),
        }
    }

    /// Whether every quest and alias has its scripts and none of them still initialises, or the
    /// patience for the ones that do ran out. Once true it stays true: a later reset or reattach
    /// does not take it back.
    pub(super) fn is_done(&self) -> bool {
        matches!(self.progress, Progress::Initialised | Progress::GaveUp)
    }

    /// Whether the pass ended because its patience ran out.
    #[cfg(test)]
    pub(super) fn gave_up(&self) -> bool {
        matches!(self.progress, Progress::GaveUp)
    }

    /// Notes that the objects' `OnInit` finished, as far as the machine knows, or that the pass
    /// waited `INIT_PATIENCE` for them. The frame calls it after its scripts ran, since a frame's
    /// budget may end before the queued `OnInit`s did; `dt` is the frame's game time.
    pub(super) fn settle(&mut self, vm: &ScriptVm, dt: f32) {
        let Progress::Attached { waited } = &mut self.progress else {
            return;
        };
        let busy: Vec<&HostIdentity> = self
            .scripted
            .iter()
            .filter(|form| vm.is_busy(form))
            .collect();
        if busy.is_empty() {
            self.finish(Progress::Initialised);
            return;
        }
        *waited += dt;
        if *waited >= INIT_PATIENCE {
            let names: Vec<String> = busy.iter().map(|form| form.key.clone()).collect();
            tracing::warn!(
                target: LOG_TARGET,
                "{} still run their OnInit after {INIT_PATIENCE} s; the game begins without waiting for them: {}",
                names.len(),
                first_named(&names)
            );
            for name in &names {
                tracing::debug!(target: WAITER_LINES_TARGET, "{name} still runs its OnInit; the game begins without waiting for it");
            }
            self.finish(Progress::GaveUp);
        }
    }

    fn finish(&mut self, outcome: Progress) {
        self.progress = outcome;
        tracing::info!(target: LOG_TARGET, "quests ready: the scripts are attached and initialised");
    }

    /// Attaches as many script objects as the budget allows. An object without scripts only
    /// becomes a form, which costs no budget.
    pub(super) fn advance(&mut self, vm: &mut ScriptVm, budget: &mut dyn Budget, sim: &SimWorld) {
        if matches!(self.progress, Progress::Waiting) {
            let objects = sim.quest_script_objects().map(|entry| entry.object);
            self.progress = Progress::Running(objects.collect());
        }
        let Progress::Running(queue) = &mut self.progress else {
            return;
        };
        while let Some(object) = queue.front() {
            let scripts = self.scripts.of(&object.host_key());
            if !scripts.is_empty() && !budget.take_step() {
                return;
            }
            attach_object(vm, sim, object, scripts);
            if !scripts.is_empty() {
                self.scripted.push(object_form(object).identity);
            }
            queue.pop_front();
        }
        tracing::info!(
            target: LOG_TARGET,
            "quest attach pass finished: {} objects have scripts",
            self.scripted.len()
        );
        self.progress = Progress::Attached { waited: 0.0 };
    }

    /// Where the pass stands, for a report that names what holds the new game.
    pub(super) fn describe(&self, vm: &ScriptVm) -> String {
        match &self.progress {
            Progress::Waiting => "the attach pass has not listed the quests yet".to_owned(),
            Progress::Running(left) => {
                format!(
                    "the attach pass runs, {} objects left to attach",
                    left.len()
                )
            }
            Progress::Attached { waited } => {
                let busy = self.busy_entries(vm);
                format!(
                    "the attach pass waited {waited:.1} s for the OnInit of {} objects: {}",
                    busy.len(),
                    first_named(&busy)
                )
            }
            Progress::Initialised => "the attach pass is done".to_owned(),
            Progress::GaveUp => "the attach pass gave up waiting".to_owned(),
        }
    }

    /// A line for every object whose `OnInit` the pass still waits for: its key and what keeps it
    /// busy. Empty unless the pass waits for the `OnInit` of its objects.
    pub(super) fn busy_entries(&self, vm: &ScriptVm) -> Vec<String> {
        if !matches!(self.progress, Progress::Attached { .. }) {
            return Vec::new();
        }
        self.scripted
            .iter()
            .filter(|form| vm.is_busy(form))
            .map(|form| format!("{} ({})", form.key, vm.describe_busy(form).join("; ")))
            .collect()
    }

    /// The objects that got at least one script so far: the forms the pass waits for.
    pub(super) fn scripted(&self) -> &[HostIdentity] {
        &self.scripted
    }

    /// The scripts the data attaches, by host key; a scene's fragment scripts are among them.
    pub(super) fn scripts(&self) -> &QuestScripts {
        &self.scripts
    }

    /// Attaches the scripts of these objects again, after their instances were removed.
    pub(super) fn reattach(&self, vm: &mut ScriptVm, sim: &SimWorld, objects: &[ScriptObject]) {
        for object in objects {
            attach_object(vm, sim, object, self.scripts.of(&object.host_key()));
        }
    }
}

fn attach_object(
    vm: &mut ScriptVm,
    sim: &SimWorld,
    object: &ScriptObject,
    scripts: &[AttachedScript],
) {
    attach_form(vm, sim, &object_form(object), scripts);
}

/// Registers the form and attaches the scripts to it, their properties resolved through the
/// quest system.
pub(super) fn attach_form(
    vm: &mut ScriptVm,
    sim: &SimWorld,
    form: &HostForm,
    scripts: &[AttachedScript],
) {
    vm.register_form(form);
    for script in scripts {
        let properties = resolve_properties(vm, sim, &script.properties);
        match vm.attach(form, &script.name, &properties) {
            Ok(()) => tracing::debug!(
                target: LOG_TARGET,
                "attach {} to {}",
                script.name,
                form.identity.key
            ),
            Err(error) => tracing::warn!(
                target: LOG_TARGET,
                "on {}: {error}",
                form.identity.key
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(count: usize) -> Vec<String> {
        (0..count).map(|index| format!("entry{index}")).collect()
    }

    #[test]
    fn a_few_waiters_are_all_named() {
        assert_eq!(
            first_named(&entries(NAMED_WAITERS)),
            "entry0, entry1, entry2"
        );
        assert_eq!(first_named(&entries(1)), "entry0");
        assert_eq!(first_named(&[]), "");
    }

    #[test]
    fn many_waiters_are_the_first_few_and_the_count_of_the_rest() {
        assert_eq!(
            first_named(&entries(NAMED_WAITERS + 1)),
            "entry0, entry1, entry2, and 1 more"
        );
        let many = first_named(&entries(3150));
        assert_eq!(many, "entry0, entry1, entry2, and 3147 more");
    }
}
