//! The alias fill step of a quest start: the trait the fill algorithms plug into, and the direct
//! filler that serves until they exist.

use std::collections::HashMap;

use super::errors::DeferredFill;
use super::events::StoryEvent;
use super::facts::RefTypes;
use super::keys::{AliasKind, LocationKey, QuestKey, RefKey, ScriptRef};
use super::state::{AliasContent, QuestState, Reservations};
use crate::assets::db::quests::{Alias, AliasFill, Quest};
use crate::conditions::ConditionContext;

/// Decides what each alias of a starting quest holds. Reads only: the start commits the
/// decisions after every check passed.
pub(crate) trait AliasFiller: Send {
    /// One decision per alias of `request.quest`, in record order. Later aliases may depend on
    /// earlier decisions of the same call, which the filler tracks itself.
    fn fill(&self, request: &FillRequest<'_>) -> Vec<AliasDecision>;
}

#[allow(
    dead_code,
    reason = "the fills that search the world read the story, the other quests, the reservations \
              and the conditions; the direct filler needs only the quest and the facts"
)]
pub(crate) struct FillRequest<'a> {
    pub quest: &'a Quest,
    pub story: Option<&'a StoryEvent>,
    /// Every quest's state, for fills that read another quest's alias.
    pub states: &'a HashMap<QuestKey, QuestState>,
    pub reservations: &'a Reservations,
    pub facts: &'a RefTypes,
    /// The quest conditions with the caller's script context.
    pub conditions: &'a dyn ConditionContext,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct AliasDecision {
    pub alias_id: u32,
    pub outcome: FillOutcome,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum FillOutcome {
    Filled(AliasContent),
    /// The data gives the alias nothing to hold.
    Empty,
    #[allow(dead_code, reason = "the fills that search the world report failures")]
    Failed(super::errors::FillFailure),
    Deferred(DeferredFill),
}

/// Fills only what the data names outright: a forced reference and a specific location. Every
/// fill that searches the world or reads another alias is reported deferred, by its type.
pub(crate) struct DirectFiller;

impl AliasFiller for DirectFiller {
    fn fill(&self, request: &FillRequest<'_>) -> Vec<AliasDecision> {
        request
            .quest
            .aliases_in_record_order()
            .into_iter()
            .map(|alias| AliasDecision {
                alias_id: alias.alias_id,
                outcome: direct_outcome(alias, request.facts),
            })
            .collect()
    }
}

fn direct_outcome(alias: &Alias, facts: &RefTypes) -> FillOutcome {
    let deferred = FillOutcome::Deferred;
    match (&alias.fill, alias.kind) {
        (AliasFill::None, _) => FillOutcome::Empty,
        (_, AliasKind::Collection) => deferred(DeferredFill::CollectionMultiFill),
        (AliasFill::Forced { reference }, _) => {
            let key = RefKey::new(reference.as_str());
            FillOutcome::Filled(AliasContent::Ref(ScriptRef {
                script_type: facts.of_placed(&key),
                key,
            }))
        }
        (AliasFill::SpecificLocation { location }, _) => {
            FillOutcome::Filled(AliasContent::Location(LocationKey::new(location.as_str())))
        }
        (AliasFill::NearAlias { .. }, _) => deferred(DeferredFill::NearAlias),
        (AliasFill::FromEvent { .. }, _) => deferred(DeferredFill::FromEvent),
        (AliasFill::Create { .. }, _) => deferred(DeferredFill::Create),
        (
            AliasFill::Conditions
            | AliasFill::UniqueActor { .. }
            | AliasFill::LocationAliasRef { .. }
            | AliasFill::AliasLocation { .. }
            | AliasFill::External { .. },
            _,
        ) => deferred(DeferredFill::NotBuilt),
    }
}
