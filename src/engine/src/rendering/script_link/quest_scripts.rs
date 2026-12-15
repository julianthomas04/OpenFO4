//! The scripts the data attaches to quests and aliases, and the pass that attaches them once the
//! quest system lists its quests and aliases.

use std::collections::{HashMap, VecDeque};

use super::quests::{object_form, resolve_properties};
use crate::assets::db::scripts::{AttachedScript, QuestAttachment};
use crate::papyrus::{Budget, LOG_TARGET, ScriptVm};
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

    fn of(&self, host_key: &str) -> &[AttachedScript] {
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

enum Progress {
    /// The quest system's listing is not taken yet.
    Waiting,
    /// The quests and aliases whose forms and scripts are not attached yet, in listing order.
    Running(VecDeque<ScriptObject>),
    Done,
}

/// Makes a form of every quest and alias the quest system lists and attaches their scripts, a
/// script object at a time within the frame's budget. The scripts' instances exist when it is
/// done, which is when the quest system may start evaluating conditions that read them.
pub(super) struct QuestAttachPass {
    scripts: QuestScripts,
    progress: Progress,
}

impl QuestAttachPass {
    pub(super) fn new(scripts: QuestScripts) -> Self {
        Self {
            scripts,
            progress: Progress::Waiting,
        }
    }

    pub(super) fn is_done(&self) -> bool {
        matches!(self.progress, Progress::Done)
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
            queue.pop_front();
        }
        self.progress = Progress::Done;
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
    let form = object_form(object);
    vm.register_form(&form);
    for script in scripts {
        let properties = resolve_properties(vm, sim, &script.properties);
        match vm.attach(&form, &script.name, &properties) {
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
