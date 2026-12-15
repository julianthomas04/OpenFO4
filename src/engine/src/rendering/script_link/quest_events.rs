//! What the quest system reports becomes work for the machine: the events of quests and aliases,
//! the fragment functions of the stages, and the story events. The quest system names no script,
//! function or handler; this is where the data's fragment rows and the handlers' names come in.

use std::collections::{HashMap, HashSet};

use super::quests::reference_form;
use super::{EventArg, Route, Work, identity};
use crate::assets::db::scripts::ScriptFragment;
use crate::papyrus::{LOG_TARGET, ScriptVm};
use crate::sim::{
    AliasKey, AliasKind, AliasTarget, LocationKey, QuestEvent, QuestEventRecord, QuestKey,
    ScriptObject, ScriptRef, SimWorld, StoryEvent,
};

/// The `script_fragments.kind` of a quest stage's fragment function.
const QUEST_STAGE: &str = "quest_stage";

const KEYWORD: &str = "Keyword";
const LOCATION: &str = "Location";

/// A fragment function of a quest stage's log entry.
#[derive(Debug, PartialEq, Eq)]
struct StageFragment {
    entry: u32,
    script: String,
    function: String,
}

/// The fragment functions of every quest stage, by quest and stage, in row order.
#[derive(Default)]
pub(crate) struct StageFragments {
    by_stage: HashMap<(String, u16), Vec<StageFragment>>,
}

impl StageFragments {
    pub(crate) fn from_rows(rows: Vec<ScriptFragment>) -> Self {
        let mut by_stage: HashMap<(String, u16), Vec<StageFragment>> = HashMap::new();
        for row in rows.into_iter().filter(|row| row.kind == QUEST_STAGE) {
            let position = row.stage.zip(row.stage_index).and_then(|(stage, entry)| {
                Some((u16::try_from(stage).ok()?, u32::try_from(entry).ok()?))
            });
            let Some((stage, entry)) = position else {
                tracing::warn!(
                    target: LOG_TARGET,
                    "the fragment {} of {} names no valid stage and entry and never runs",
                    row.function,
                    row.owner
                );
                continue;
            };
            by_stage
                .entry((row.owner, stage))
                .or_default()
                .push(StageFragment {
                    entry,
                    script: row.script,
                    function: row.function,
                });
        }
        Self { by_stage }
    }

    /// The fragments of `stage` whose log entry is among `entries`, in row order.
    fn run_for<'a>(
        &'a self,
        quest: &QuestKey,
        stage: u16,
        entries: &'a [u32],
    ) -> impl Iterator<Item = &'a StageFragment> {
        self.by_stage
            .get(&(quest.as_str().to_owned(), stage))
            .into_iter()
            .flatten()
            .filter(|fragment| entries.contains(&fragment.entry))
    }
}

/// An alias that holds a reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Holder {
    pub(super) alias: AliasKey,
    pub(super) kind: AliasKind,
}

/// Turns the quest system's script events into work, and remembers which aliases hold which
/// references from the events it saw, so reference events reach the alias scripts that hear them
/// at the point of the event stream the script side has reached.
#[derive(Default)]
pub(super) struct QuestEvents {
    fragments: StageFragments,
    holders: HashMap<String, Vec<Holder>>,
    /// The collection aliases that heard `OnAliasInit` since their quest started.
    initialised: HashSet<AliasKey>,
    kinds: Option<HashMap<AliasKey, AliasKind>>,
    /// The aliases that lost a target and were not filled again since: the ones a stop of their
    /// quest shuts down.
    emptied: Vec<AliasKey>,
    /// The sequence number after the last event drained.
    next_seq: u64,
}

impl QuestEvents {
    pub(super) fn new(fragments: StageFragments) -> Self {
        Self {
            fragments,
            ..Self::default()
        }
    }

    /// Whether the quest system recorded events that were not translated yet.
    pub(super) fn has_new(&self, sim: &SimWorld) -> bool {
        sim.next_quest_event_seq() > self.next_seq
    }

    /// The aliases holding the reference, as of the events translated so far.
    pub(super) fn holders_of(&self, reference: &str) -> &[Holder] {
        self.holders.get(reference).map_or(&[], Vec::as_slice)
    }

    /// The references held by an alias whose scripts handle `event`, as of the events translated
    /// so far.
    pub(super) fn references_held_for(&self, vm: &ScriptVm, event: &str) -> HashSet<String> {
        let mut handles: HashMap<&AliasKey, bool> = HashMap::new();
        self.holders
            .iter()
            .filter(|(_, holders)| {
                holders.iter().any(|holder| {
                    *handles.entry(&holder.alias).or_insert_with(|| {
                        vm.handles_event(&identity(&holder.alias.to_string()), event)
                    })
                })
            })
            .map(|(reference, _)| reference.clone())
            .collect()
    }

    /// Drains the quest system's script events and translates them, in sequence order.
    pub(super) fn drain(&mut self, sim: &mut SimWorld) -> Vec<Work> {
        self.translate_batch(sim.drain_quest_events(), sim)
    }

    fn translate_batch(&mut self, mut records: Vec<QuestEventRecord>, sim: &SimWorld) -> Vec<Work> {
        records.sort_by_key(|record| record.seq);
        if let Some(newest) = records.iter().map(|record| record.seq).max() {
            self.next_seq = self.next_seq.max(newest + 1);
        }
        let mut work = Vec::new();
        for record in records {
            self.translate(record, sim, &mut work);
        }
        work
    }

    fn translate(&mut self, record: QuestEventRecord, sim: &SimWorld, work: &mut Vec<Work>) {
        match record.event {
            QuestEvent::Started { quest, story } => {
                work.push(post("OnQuestInit", quest.as_str(), Vec::new()));
                if let Some(story) = story {
                    work.extend(story_event(quest.as_str(), &story));
                }
            }
            QuestEvent::Stopped { quest } => {
                self.initialised.retain(|alias| alias.quest() != &quest);
                let (shut, kept): (Vec<AliasKey>, Vec<AliasKey>) =
                    std::mem::take(&mut self.emptied)
                        .into_iter()
                        .partition(|alias| alias.quest() == &quest);
                self.emptied = kept;
                work.extend(
                    shut.iter()
                        .map(|alias| post("OnAliasShutdown", &alias.to_string(), Vec::new())),
                );
                work.push(post("OnQuestShutdown", quest.as_str(), Vec::new()));
            }
            QuestEvent::Reset { quest } => {
                let objects = objects_of(sim, &quest);
                work.push(Work::Reset {
                    quest: quest.clone(),
                    objects: objects.clone(),
                });
                work.push(post("OnReset", quest.as_str(), Vec::new()));
                work.extend(
                    objects
                        .iter()
                        .filter(|object| matches!(object, ScriptObject::Alias { .. }))
                        .map(|alias| post("OnAliasReset", &alias.host_key(), Vec::new())),
                );
            }
            QuestEvent::AliasFilled { alias, target } => {
                self.emptied.retain(|emptied| emptied != &alias);
                let init = match target {
                    AliasTarget::Ref(reference) => self.hold(sim, &alias, &reference),
                    AliasTarget::Location(_) => true,
                };
                if init {
                    work.push(post("OnAliasInit", &alias.to_string(), Vec::new()));
                }
            }
            QuestEvent::AliasCleared { alias, target } => {
                if let AliasTarget::Ref(reference) = target {
                    self.forget_holder(reference.key.as_str(), &alias);
                }
                if !self.emptied.contains(&alias) {
                    self.emptied.push(alias);
                }
            }
            QuestEvent::StageSet {
                quest,
                stage,
                entries,
            } => {
                work.extend(
                    self.fragments
                        .run_for(&quest, stage, &entries)
                        .map(|fragment| Work::Call {
                            form: quest.as_str().to_owned(),
                            script: fragment.script.clone(),
                            function: fragment.function.clone(),
                            args: Vec::new(),
                        }),
                );
                let item = entries
                    .first()
                    .map_or(0, |entry| i32::try_from(*entry).unwrap_or(i32::MAX));
                work.push(post(
                    "OnStageSet",
                    quest.as_str(),
                    vec![EventArg::Int(i32::from(stage)), EventArg::Int(item)],
                ));
            }
        }
    }

    /// Records that `alias` holds `reference`; whether the fill gives the alias its `OnAliasInit`.
    fn hold(&mut self, sim: &SimWorld, alias: &AliasKey, reference: &ScriptRef) -> bool {
        let kind = self.kind_of(sim, alias);
        self.holders
            .entry(reference.key.as_str().to_owned())
            .or_default()
            .push(Holder {
                alias: alias.clone(),
                kind,
            });
        kind == AliasKind::Reference
            || (kind == AliasKind::Collection && self.initialised.insert(alias.clone()))
    }

    fn forget_holder(&mut self, reference: &str, alias: &AliasKey) {
        let Some(holders) = self.holders.get_mut(reference) else {
            return;
        };
        if let Some(position) = holders.iter().position(|holder| &holder.alias == alias) {
            holders.remove(position);
        }
        if holders.is_empty() {
            self.holders.remove(reference);
        }
    }

    /// The kind of an alias, from the catalog the quest system lists.
    fn kind_of(&mut self, sim: &SimWorld, alias: &AliasKey) -> AliasKind {
        let kinds = self.kinds.get_or_insert_with(|| {
            sim.quest_script_objects()
                .filter_map(|entry| match entry.object {
                    ScriptObject::Alias { key, kind } => Some((key, kind)),
                    ScriptObject::Quest(_) => None,
                })
                .collect()
        });
        kinds.get(alias).copied().unwrap_or(AliasKind::Reference)
    }
}

fn post(event: &'static str, key: &str, args: Vec<EventArg>) -> Work {
    Work::Post {
        event,
        key: key.to_owned(),
        args,
        route: Route::Direct,
    }
}

/// The quest and its aliases, the script objects that are the quest's own.
pub(super) fn objects_of(sim: &SimWorld, quest: &QuestKey) -> Vec<ScriptObject> {
    sim.quest_script_objects()
        .map(|entry| entry.object)
        .filter(|object| match object {
            ScriptObject::Quest(key) => key == quest,
            ScriptObject::Alias { key, .. } => key.quest() == quest,
        })
        .collect()
}

fn reference_arg(reference: Option<&ScriptRef>) -> EventArg {
    reference.map_or(EventArg::None, |reference| {
        let form = reference_form(reference);
        EventArg::typed(form.identity.key, form.native_type)
    })
}

fn typed_arg(key: Option<&str>, native_type: &str) -> EventArg {
    key.map_or(EventArg::None, |key| EventArg::typed(key, native_type))
}

/// The `OnStory*` handler of the story event that started the quest, with its arguments in the
/// order the handler declares them. Only the codes whose handler is bound are delivered.
fn story_event(quest: &str, story: &StoryEvent) -> Option<Work> {
    let location =
        |key: &Option<LocationKey>| typed_arg(key.as_ref().map(LocationKey::as_str), LOCATION);
    let (event, args) = match &story.code.0 {
        b"SCPT" => (
            "OnStoryScript",
            vec![
                typed_arg(story.k1.as_deref(), KEYWORD),
                location(&story.l1),
                reference_arg(story.r1.as_ref()),
                reference_arg(story.r2.as_ref()),
                EventArg::Int(story.v1.unwrap_or(0)),
                EventArg::Int(story.v2.unwrap_or(0)),
            ],
        ),
        b"CLOC" => (
            "OnStoryChangeLocation",
            vec![
                reference_arg(story.r1.as_ref()),
                location(&story.l1),
                location(&story.l2),
            ],
        ),
        code => {
            tracing::debug!(
                target: LOG_TARGET,
                "the story event {} of {quest} has no bound handler",
                String::from_utf8_lossy(code)
            );
            return None;
        }
    };
    Some(post(event, quest, args))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_misordered_batch_is_translated_in_order_and_the_next_sequence_follows_the_newest() {
        let sim = crate::sim::test_world::flat_world();
        let stopped = |seq, quest: &str| QuestEventRecord {
            seq,
            event: QuestEvent::Stopped {
                quest: QuestKey::new(quest),
            },
        };
        let mut events = QuestEvents::default();

        let work = events.translate_batch(
            vec![stopped(5, "C"), stopped(3, "A"), stopped(4, "B")],
            &sim,
        );

        let keys: Vec<&str> = work
            .iter()
            .filter_map(|work| match work {
                Work::Post { key, .. } => Some(key.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(keys, ["A", "B", "C"]);
        assert_eq!(events.next_seq, 6);
    }
}
