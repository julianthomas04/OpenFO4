//! The live quest state and the world facts as the condition evaluator reads them.

use std::borrow::Cow;
use std::collections::BTreeMap;

use super::QuestSystem;
use super::keys::{QuestKey, RefKey};
use super::rules;
use super::script_vars::ScriptContext;
use super::state::{AliasContent, QuestState};
use super::world_facts::{ReferenceLocation, WorldFacts};
use crate::conditions::{ConditionContext, PLAYER_BASE, PLAYER_REF, RunOn, Subject};
use crate::sim::globals::GlobalStore;
use crate::sim::world_clock::WorldClock;

/// Quest state, globals, the clock and the world facts, plus the caller's script variables. What
/// it does not know (the player's cell or worldspace, the player's traits from character creation) stays
/// unanswered.
pub(crate) struct QuestConditionView<'a> {
    pub(crate) quests: &'a QuestSystem,
    pub(crate) globals: &'a GlobalStore,
    pub(crate) clock: &'a WorldClock,
    pub(crate) facts: &'a WorldFacts,
    pub(crate) scripts: &'a ScriptContext<'a>,
}

/// The run-on bindings of a quest's own conditions (log entries): the player as subject, and
/// the quest's aliases as they are now.
pub(crate) struct QuestAliases<'a>(pub(crate) &'a BTreeMap<u32, AliasContent>);

impl RunOn for QuestAliases<'_> {
    fn subject(&self) -> Option<Subject<'_>> {
        None
    }

    fn alias(&self, alias_id: u32) -> Option<Subject<'_>> {
        self.0.get(&alias_id)?.subject()
    }
}

impl QuestConditionView<'_> {
    fn state(&self, quest: &str) -> Option<&QuestState> {
        self.quests.states.get(&QuestKey::new(quest))
    }
}

impl ConditionContext for QuestConditionView<'_> {
    fn game_hour(&self) -> f32 {
        self.clock.hour()
    }

    fn global(&self, key: &str) -> Option<f32> {
        let form_key = self.globals.lookup_key(key)?;
        self.globals.value(form_key, self.clock).ok()
    }

    fn quest_running(&self, quest: &str) -> bool {
        self.state(quest).is_some_and(QuestState::is_running)
    }

    fn quest_stage(&self, quest: &str) -> i32 {
        self.state(quest)
            .map_or(0, |state| i32::from(state.current_stage))
    }

    fn stage_done(&self, quest: &str, stage: i32) -> bool {
        let (Some(state), Ok(stage)) = (self.state(quest), u16::try_from(stage)) else {
            return false;
        };
        state.stages_done.contains(&stage)
    }

    fn vm_quest_variable(&self, quest: &str, variable: &str) -> Option<f32> {
        self.scripts
            .variables
            .quest_variable(&QuestKey::new(quest), variable)
    }

    fn vm_script_variable(&self, reference: &str, script: &str, variable: &str) -> Option<f32> {
        self.scripts
            .variables
            .reference_variable(&RefKey::new(reference), script, variable)
    }

    /// Answered as `FreshWorldContext` answers it, the footstep sounds' reading.
    fn is_first_person(&self) -> bool {
        true
    }

    /// Answered as `FreshWorldContext` answers it: the engine grants no perks yet.
    fn has_silent_running_perk(&self) -> bool {
        false
    }

    fn is_in_interior(&self) -> Option<bool> {
        None
    }

    /// Where the engine last reported the player; unknown until the first report.
    fn in_current_location(&self, location: &str) -> Option<bool> {
        match self.facts.player_location() {
            ReferenceLocation::Unknown => None,
            ReferenceLocation::Nowhere => Some(false),
            ReferenceLocation::At(current) => Some(self.facts.location_within(current, location)),
        }
    }

    fn quest_completed(&self, quest: &str) -> Option<bool> {
        Some(self.state(quest).is_some_and(|state| state.completed))
    }

    fn reference_base(&self, reference: &str) -> Option<Cow<'_, str>> {
        if reference == PLAYER_REF {
            return Some(Cow::Borrowed(PLAYER_BASE));
        }
        Some(match self.facts.known_reference(reference)? {
            Cow::Borrowed(placed) => Cow::Borrowed(rules::is_id_subject(&placed.base, reference)),
            Cow::Owned(placed) => {
                Cow::Owned(rules::is_id_subject(&placed.base, reference).to_owned())
            }
        })
    }

    fn reference_has_ref_type(&self, reference: &str, ref_type: &str) -> Option<bool> {
        self.facts.has_ref_type(reference, ref_type)
    }

    fn reference_linked_to(
        &self,
        reference: &str,
        target: &str,
        keyword: Option<&str>,
    ) -> Option<bool> {
        self.facts.linked_to(reference, target, keyword)
    }

    /// The engine has no death: the player lives, and a placed actor is dead only if it starts
    /// dead.
    fn reference_dead(&self, reference: &str) -> Option<bool> {
        if reference == PLAYER_REF {
            return Some(false);
        }
        self.facts.known_reference(reference)?.dead
    }

    fn reference_has_keyword(&self, reference: &str, keyword: &str) -> Option<bool> {
        self.facts.has_keyword(reference, keyword)
    }

    fn reference_in_location(&self, reference: &str, location: &str) -> Option<bool> {
        match self.facts.reference_location(reference) {
            ReferenceLocation::Unknown => None,
            ReferenceLocation::Nowhere => Some(false),
            ReferenceLocation::At(current) => Some(self.facts.location_within(current, location)),
        }
    }

    fn reference_in_cell(&self, reference: &str, cell: &str) -> Option<bool> {
        let placed = self.facts.known_reference(reference)?;
        Some(placed.cell.as_deref() == Some(cell))
    }

    fn actor_in_faction(&self, reference: &str, faction: &str) -> Option<bool> {
        self.facts.in_faction(reference, faction)
    }

    fn actor_has_voice_type(&self, reference: &str, voice_type: &str) -> Option<bool> {
        self.facts.has_voice_type(reference, voice_type)
    }

    fn actor_is_race(&self, reference: &str, race: &str) -> Option<bool> {
        self.facts.is_race(reference, race)
    }

    fn actor_is_female(&self, reference: &str) -> Option<bool> {
        self.facts.is_female(reference)
    }

    fn location_has_keyword(&self, location: &str, keyword: &str) -> Option<bool> {
        self.facts.location_has_keyword(location, keyword)
    }

    fn location_has_ref_type(&self, location: &str, ref_type: &str) -> Option<bool> {
        self.facts.location_has_ref_type(location, ref_type)
    }

    fn form_has_keyword(&self, form: &str, keyword: &str) -> Option<bool> {
    fn reference_location_has_keyword(&self, reference: &str, keyword: &str) -> Option<bool> {
        match self.facts.reference_location(reference) {
            ReferenceLocation::Unknown => None,
            ReferenceLocation::Nowhere => Some(false),
            ReferenceLocation::At(current) => self.facts.location_has_keyword(current, keyword),
        }
    }

        self.facts.form_has_keyword(form, keyword)
    }

    fn form_list(&self, form: &str) -> Option<&[String]> {
        self.facts.form_list(form)
    }
}
