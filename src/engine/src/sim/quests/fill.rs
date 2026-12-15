//! The alias fill step of a quest start: the trait the fill algorithms plug into, and the filler
//! that fills every alias the data and the world facts decide.

use std::collections::{BTreeMap, HashMap};

use super::created::{CreatePlacement, CreatedReference};
use super::errors::{DeferredFill, FillFailure};
use super::events::{AliasEventMember, StoryEvent};
use super::facts::RefTypes;
use super::keys::{AliasKey, AliasKind, LocationKey, QuestKey, RefKey, RefScriptType, ScriptRef};
use super::rules;
use super::state::{AliasContent, QuestState, Reservations};
use super::world_facts::{ReferenceLocation, Space, WorldFacts};
use crate::assets::db::quests::{Alias, AliasFill, Quest};
use crate::conditions::{ConditionContext, RunOn, Subject, evaluate_on};

/// Decides what each alias of a starting quest holds. Reads only: the start commits the
/// decisions after every check passed.
pub(crate) trait AliasFiller: Send {
    /// One decision per alias of `request.quest`, in record order. Later aliases may depend on
    /// earlier decisions of the same call, which the filler tracks itself.
    fn fill(&self, request: &FillRequest<'_>) -> Vec<AliasDecision>;
}

pub(crate) struct FillRequest<'a> {
    pub quest: &'a Quest,
    /// The event the quest starts from; `None` for any start without one.
    pub story: Option<&'a StoryEvent>,
    /// Every quest's state, for fills that read another quest's alias.
    pub states: &'a HashMap<QuestKey, QuestState>,
    pub reservations: &'a Reservations,
    pub facts: &'a RefTypes,
    pub world: &'a WorldFacts,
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
    /// The alias holds a reference that does not exist yet: the start registers it when it
    /// commits the fill.
    Created {
        content: AliasContent,
        reference: Box<CreatedReference>,
    },
    /// The data gives the alias nothing to hold.
    Empty,
    Failed(FillFailure),
    Deferred(DeferredFill),
}

/// Fills in record order. An alias that reads another alias of the same quest reads the
/// decision made before it; a closest-to anchor that is not an earlier alias therefore reads as
/// empty.
pub(crate) struct DataFiller;

impl AliasFiller for DataFiller {
    fn fill(&self, request: &FillRequest<'_>) -> Vec<AliasDecision> {
        let quest = QuestKey::new(request.quest.form_key.as_str());
        let mut filled: BTreeMap<u32, AliasContent> = BTreeMap::new();
        let mut deferred: BTreeMap<u32, DeferredFill> = BTreeMap::new();
        let mut created: Vec<CreatedReference> = Vec::new();
        // Later aliases ask about an earlier created reference, which no world fact holds yet.
        let mut staged = Vec::new();
        request
            .quest
            .aliases_in_record_order()
            .into_iter()
            .map(|alias| {
                let outcome = Fill {
                    request,
                    quest: &quest,
                    alias,
                    filled: &filled,
                    deferred: &deferred,
                    created: &created,
                }
                .outcome();
                match &outcome {
                    FillOutcome::Filled(content) => {
                        filled.insert(alias.alias_id, content.clone());
                    }
                    FillOutcome::Created { content, reference } => {
                        filled.insert(alias.alias_id, content.clone());
                        staged.push(
                            request
                                .world
                                .created()
                                .stage(CreatedReference::clone(reference)),
                        );
                        created.push(CreatedReference::clone(reference));
                    }
                    FillOutcome::Deferred(reason) => {
                        deferred.insert(alias.alias_id, reason.clone());
                    }
                    FillOutcome::Empty | FillOutcome::Failed(_) => {}
                }
                AliasDecision {
                    alias_id: alias.alias_id,
                    outcome,
                }
            })
            .collect()
    }
}

/// The run-on bindings of a fill condition: the candidate, and the aliases decided so far.
struct FillBindings<'a> {
    subject: Subject<'a>,
    filled: &'a BTreeMap<u32, AliasContent>,
}

impl RunOn for FillBindings<'_> {
    fn subject(&self) -> Option<Subject<'_>> {
        Some(self.subject)
    }

    fn alias(&self, alias_id: u32) -> Option<Subject<'_>> {
        self.filled.get(&alias_id)?.subject()
    }
}

/// What the fill conditions say about one candidate.
enum Verdict {
    Pass,
    Fail,
    /// A condition could not be answered and an answer could make the list pass; the function
    /// that could not be answered.
    Unanswered(u16),
}

/// One alias being filled.
struct Fill<'a> {
    request: &'a FillRequest<'a>,
    quest: &'a QuestKey,
    alias: &'a Alias,
    filled: &'a BTreeMap<u32, AliasContent>,
    /// Why the aliases decided before that were deferred stayed unfilled.
    deferred: &'a BTreeMap<u32, DeferredFill>,
    /// What the aliases decided before created; the count gives the next key.
    created: &'a [CreatedReference],
}

impl Fill<'_> {
    fn outcome(&self) -> FillOutcome {
        if self.alias.kind == AliasKind::Collection {
            return self.collection_outcome();
        }
        match (&self.alias.fill, self.alias.kind) {
            (AliasFill::None, _) => FillOutcome::Empty,
            (AliasFill::NearAlias { alias, near_type }, _) => {
                match self.near_alias_candidates(*alias, *near_type) {
                    Ok(candidates) => self.first_reference(candidates),
                    Err(outcome) => outcome,
                }
            }
            (AliasFill::FromEvent { event, data }, kind) => {
                self.event_member_fill(event.as_deref(), data.as_deref(), kind)
            }
            (
                AliasFill::Create {
                    object,
                    alias,
                    mode,
                    level,
                },
                _,
            ) => self.create(object, *alias, *mode, *level),
            (AliasFill::Forced { reference }, _) => self.fixed_reference(
                &RefKey::new(reference.as_str()),
                rules::forced_fill_checks_state(),
            ),
            (AliasFill::UniqueActor { actor }, _) => {
                match self.unique_actor_placements(actor).as_slice() {
                    [] => FillOutcome::Failed(FillFailure::NoMatch),
                    [reference] => self.fixed_reference(reference, true),
                    several => FillOutcome::Failed(FillFailure::Ambiguous {
                        matches: several.len(),
                    }),
                }
            }
            (AliasFill::External { quest, alias }, _) => self.external(quest, *alias),
            (AliasFill::SpecificLocation { location }, _) => {
                self.fixed_location(&LocationKey::new(location.as_str()))
            }
            (
                AliasFill::AliasLocation {
                    reference_alias,
                    keyword,
                },
                _,
            ) => self.alias_location(*reference_alias, keyword.is_some()),
            (
                AliasFill::LocationAliasRef {
                    location_alias,
                    keyword,
                    ref_type,
                },
                _,
            ) => self.location_alias_ref(*location_alias, keyword.is_some(), ref_type),
            (AliasFill::Conditions, AliasKind::Location) => self.search_locations(),
            (AliasFill::Conditions, _) => self.search_references(),
        }
    }

    /// The member of the starting event the alias names. A start without an event leaves the
    /// alias empty; so does a member the event does not carry.
    fn event_member_fill(
        &self,
        event: Option<&str>,
        data: Option<&[u8]>,
        kind: AliasKind,
    ) -> FillOutcome {
        let Some(story) = self.request.story else {
            return FillOutcome::Failed(FillFailure::NoEvent);
        };
        let not_fillable = FillOutcome::Failed(FillFailure::EventMemberNotFillable);
        let (Some(alias_event), Some(member)) = (event, AliasEventMember::from_data(data)) else {
            return not_fillable;
        };
        if alias_event.as_bytes() != story.code.0 && !rules::from_event_fills_across_event_codes() {
            return FillOutcome::Failed(FillFailure::EventCodeMismatch {
                alias_event: alias_event.to_owned(),
                raised: String::from_utf8_lossy(&story.code.0).into_owned(),
            });
        }
        let missing = FillOutcome::Failed(FillFailure::EventMemberMissing { member });
        match (member, kind) {
            (AliasEventMember::AnyReference, AliasKind::Reference) => {
                self.any_event_reference(story)
            }
            (AliasEventMember::Ref1 | AliasEventMember::Ref2, AliasKind::Reference) => story
                .reference(member)
                .map_or(missing, |reference| self.event_reference(reference)),
            (AliasEventMember::Loc1 | AliasEventMember::Loc2, AliasKind::Location) => story
                .location(member)
                .map_or(missing, |location| self.fixed_location(location)),
            _ => not_fillable,
        }
    }

    /// A new reference of `object` at or in the reference an earlier alias holds. It stands where
    /// the anchor stands, so an anchor the facts do not place (the player, a reference no data
    /// places) leaves a world placement unbuilt; an inventory placement needs no spot.
    fn create(&self, object: &str, anchor_alias: u32, mode: u32, level: u32) -> FillOutcome {
        let Some(placement) = CreatePlacement::from_raw(mode) else {
            return FillOutcome::Deferred(DeferredFill::NotBuilt);
        };
        let Some(AliasContent::Ref(anchor)) = self.filled.get(&anchor_alias) else {
            return self.source_missing(anchor_alias);
        };
        let spot = match (self.spot_of(&anchor.key), placement) {
            (Some(spot), _) => spot,
            (None, CreatePlacement::In) => Spot::default(),
            (None, CreatePlacement::At) => return FillOutcome::Deferred(DeferredFill::NotBuilt),
        };
        // The six digits of the key counter are used up: a session never gets there.
        let Some(key) = self
            .request
            .world
            .created()
            .upcoming_key(self.created.len())
        else {
            return FillOutcome::Deferred(DeferredFill::NotBuilt);
        };
        let script_type = if self.request.world.is_actor_base(object) {
            RefScriptType::Actor
        } else {
            RefScriptType::ObjectReference
        };
        let held = ScriptRef {
            key: key.clone(),
            script_type,
        };
        let content = if self.alias.kind == AliasKind::Collection {
            AliasContent::Collection(vec![held])
        } else {
            AliasContent::Ref(held)
        };
        let reference = CreatedReference {
            key: key.clone(),
            base: rules::created_base(object).to_owned(),
            script_type,
            placement,
            anchor: anchor.key.clone(),
            level,
            owner: self.own_alias(self.alias.alias_id),
            cell: spot.cell,
            space: spot.space,
            position: spot.position,
        };
        // The conditions on the new reference ask the facts about it, so it is staged for them.
        let staged = self.request.world.created().stage(reference.clone());
        let checked = self.checked(Subject::Reference(key.as_str()), content);
        drop(staged);
        match checked {
            FillOutcome::Filled(content) => FillOutcome::Created {
                content,
                reference: Box::new(reference),
            },
            other => other,
        }
    }

    /// Where a reference stands: a reference an earlier alias created (staged for the fill), or
    /// one the facts hold.
    fn spot_of(&self, reference: &RefKey) -> Option<Spot> {
        let placed = self.request.world.known_reference(reference.as_str())?;
        Some(Spot {
            cell: placed.cell.clone(),
            space: placed.space.clone(),
            position: placed.position,
        })
    }

    /// An event reference keeps the type the event gave it.
    fn event_reference(&self, reference: &ScriptRef) -> FillOutcome {
        if self.held_by_earlier_alias(&reference.key) {
            return FillOutcome::Failed(FillFailure::NoMatch);
        }
        if rules::from_event_fill_checks_state()
            && let Err(failure) = self.available(&reference.key)
        {
            return FillOutcome::Failed(failure);
        }
        let content = AliasContent::Ref(reference.clone());
        self.checked(Subject::Reference(reference.key.as_str()), content)
    }

    fn any_event_reference(&self, story: &StoryEvent) -> FillOutcome {
        let candidates: Vec<ScriptRef> = rules::any_event_member_candidates()
            .into_iter()
            .filter_map(|member| story.reference(member).cloned())
            .collect();
        if candidates.is_empty() {
            return FillOutcome::Failed(FillFailure::EventMemberMissing {
                member: AliasEventMember::AnyReference,
            });
        }
        let from_event = self.first_passing(
            candidates,
            |candidate| &candidate.key,
            |candidate| candidate,
        );
        if rules::any_event_member_falls_back_to_search()
            && matches!(from_event, FillOutcome::Failed(FillFailure::NoMatch))
            && let found @ FillOutcome::Filled(_) = self.search_references()
        {
            return found;
        }
        from_event
    }

    fn unique_actor_placements(&self, actor: &str) -> Vec<RefKey> {
        let world = self.request.world;
        let mut placements = world.actors_of(actor);
        if !rules::unique_actor_counts_disabled() {
            placements.retain(|reference| {
                world
                    .reference(reference.as_str())
                    .is_none_or(|placed| !placed.initially_hidden)
            });
        }
        placements
    }

    fn own_alias(&self, alias_id: u32) -> AliasKey {
        AliasKey::new(self.quest.clone(), alias_id)
    }

    /// The outcome of reading an earlier alias that holds nothing: the deferral of its fill, else
    /// its emptiness.
    fn source_missing(&self, alias_id: u32) -> FillOutcome {
        match self.deferred.get(&alias_id) {
            Some(reason) => FillOutcome::Deferred(reason.clone()),
            None => FillOutcome::Failed(FillFailure::SourceEmpty {
                alias: self.own_alias(alias_id),
            }),
        }
    }

    fn verdict(&self, subject: Subject<'_>) -> Verdict {
        let evaluation = evaluate_on(
            &self.alias.conditions,
            self.request.conditions,
            &FillBindings {
                subject,
                filled: self.filled,
            },
        );
        match (evaluation.passed, evaluation.unanswered.first()) {
            (true, _) => Verdict::Pass,
            (false, Some(unanswered)) if evaluation.could_pass => {
                Verdict::Unanswered(unanswered.function)
            }
            (false, _) => Verdict::Fail,
        }
    }

    fn checked(&self, subject: Subject<'_>, content: AliasContent) -> FillOutcome {
        match self.verdict(subject) {
            Verdict::Pass => FillOutcome::Filled(content),
            Verdict::Fail => FillOutcome::Failed(FillFailure::NoMatch),
            Verdict::Unanswered(function) => {
                FillOutcome::Failed(FillFailure::NotPassed { function })
            }
        }
    }

    /// Whether the reference may fill the alias by its state and reservation. The engine knows
    /// no death but Starts Dead, and no enable state but the initial one.
    fn available(&self, reference: &RefKey) -> Result<(), FillFailure> {
        if let Some(placed) = self.request.world.known_reference(reference.as_str()) {
            if placed.initially_hidden && !self.alias.allow_disabled() {
                return Err(FillFailure::InitiallyDisabled);
            }
            if placed.dead == Some(true) && !self.alias.allow_dead() {
                return Err(FillFailure::Dead);
            }
        }
        if self
            .request
            .reservations
            .held_elsewhere(reference, self.quest)
            && !self.alias.allow_reserved()
        {
            return Err(FillFailure::Reserved);
        }
        Ok(())
    }

    fn script_ref(&self, reference: RefKey) -> ScriptRef {
        ScriptRef {
            script_type: self.request.facts.of_placed(&reference),
            key: reference,
        }
    }

    /// A reference the data names outright.
    fn fixed_reference(&self, reference: &RefKey, check_state: bool) -> FillOutcome {
        if check_state && let Err(failure) = self.available(reference) {
            return FillOutcome::Failed(failure);
        }
        let content = AliasContent::Ref(self.script_ref(reference.clone()));
        self.checked(Subject::Reference(reference.as_str()), content)
    }

    fn fixed_location(&self, location: &LocationKey) -> FillOutcome {
        let content = AliasContent::Location(location.clone());
        self.checked(Subject::Location(location.as_str()), content)
    }

    /// What an alias of another quest holds now.
    fn external(&self, quest: &str, alias_id: u32) -> FillOutcome {
        let source = AliasKey::new(QuestKey::new(quest), alias_id);
        let held = self
            .request
            .states
            .get(source.quest())
            .and_then(|state| state.aliases.get(&alias_id));
        match (held, self.alias.kind) {
            (Some(AliasContent::Ref(reference)), AliasKind::Reference) => {
                if rules::external_fill_checks_state()
                    && let Err(failure) = self.available(&reference.key)
                {
                    return FillOutcome::Failed(failure);
                }
                let content = AliasContent::Ref(reference.clone());
                self.checked(Subject::Reference(reference.key.as_str()), content)
            }
            (Some(AliasContent::Location(location)), AliasKind::Location) => {
                self.fixed_location(location)
            }
            (Some(_), _) => FillOutcome::Failed(FillFailure::NoMatch),
            (None, _) => FillOutcome::Failed(FillFailure::SourceEmpty { alias: source }),
        }
    }

    /// The location of a reference alias decided before. No data names a keyword here, so a
    /// keyword stays unbuilt rather than read one way.
    fn alias_location(&self, reference_alias: u32, keyword: bool) -> FillOutcome {
        if keyword {
            return FillOutcome::Deferred(DeferredFill::NotBuilt);
        }
        let Some(AliasContent::Ref(reference)) = self.filled.get(&reference_alias) else {
            return self.source_missing(reference_alias);
        };
        match self
            .request
            .world
            .reference_location(reference.key.as_str())
        {
            // The player's place is not handed to the quest system yet.
            ReferenceLocation::Unknown => FillOutcome::Deferred(DeferredFill::NotBuilt),
            ReferenceLocation::Nowhere => FillOutcome::Failed(FillFailure::NoMatch),
            ReferenceLocation::At(location) => self.fixed_location(&LocationKey::new(location)),
        }
    }

    /// A reference of `ref_type` in the location of a location alias decided before.
    fn location_alias_ref(
        &self,
        location_alias: u32,
        keyword: bool,
        ref_type: &str,
    ) -> FillOutcome {
        match self.location_alias_candidates(location_alias, keyword, ref_type) {
            Ok(candidates) => self.first_reference(candidates),
            Err(outcome) => outcome,
        }
    }

    /// The references of `ref_type` in the location a location alias decided before holds, in the
    /// location search order; the outcome when there is no such search.
    fn location_alias_candidates(
        &self,
        location_alias: u32,
        keyword: bool,
        ref_type: &str,
    ) -> Result<Vec<RefKey>, FillOutcome> {
        if keyword {
            return Err(FillOutcome::Deferred(DeferredFill::NotBuilt));
        }
        let Some(AliasContent::Location(location)) = self.filled.get(&location_alias) else {
            return Err(self.source_missing(location_alias));
        };
        Ok(self
            .request
            .world
            .references_of_type(location.as_str(), ref_type))
    }

    /// Conditions only, on references.
    fn search_references(&self) -> FillOutcome {
        match self.reference_candidates() {
            Ok(candidates) => self.first_reference(candidates),
            Err(outcome) => outcome,
        }
    }

    /// The references a conditions search tries, in the order it tries them. The loaded area and
    /// the player's position are not handed to the quest system yet, so a fill that needs either
    /// has no candidates and stays unbuilt.
    fn reference_candidates(&self) -> Result<Vec<RefKey>, FillOutcome> {
        if self.alias.matching_ref_in_loaded_area() {
            return Err(FillOutcome::Deferred(DeferredFill::NotBuilt));
        }
        let candidates: Vec<RefKey> = self
            .request
            .world
            .searchable_references()
            .iter()
            .filter(|reference| {
                !self.alias.matching_ref_actors_only() || self.request.facts.is_actor(reference)
            })
            .cloned()
            .collect();
        if !self.alias.matching_ref_closest() {
            return Ok(candidates);
        }
        let Some(anchor_alias) = self.alias.closest_to_alias else {
            return Err(FillOutcome::Deferred(DeferredFill::NotBuilt));
        };
        let Some(AliasContent::Ref(anchor)) = self.filled.get(&anchor_alias) else {
            return Err(self.source_missing(anchor_alias));
        };
        let world = self.request.world;
        let located = |reference: &RefKey| {
            let placed = world.known_reference(reference.as_str())?;
            Some((placed.space.clone()?, placed.position))
        };
        let Some((anchor_space, anchor_position)) = located(&anchor.key) else {
            return Err(FillOutcome::Deferred(DeferredFill::NotBuilt));
        };
        let positions: Vec<_> = candidates
            .into_iter()
            .map(|reference| {
                let at = located(&reference);
                (reference, at)
            })
            .collect();
        let placed = positions
            .iter()
            .map(|(reference, at)| {
                let at = at.as_ref().map(|(space, position)| (space, *position));
                (reference.clone(), at)
            })
            .collect();
        Ok(rules::closest_first(
            (&anchor_space, anchor_position),
            placed,
        ))
    }

    /// The references linked to or from the near alias's reference, in the order they are tried.
    /// A database without the linked reference table decides none of these aliases.
    fn near_alias_candidates(
        &self,
        near_alias: u32,
        near_type: Option<u32>,
    ) -> Result<Vec<RefKey>, FillOutcome> {
        let world = self.request.world;
        if !world.has_linked_refs() {
            return Err(FillOutcome::Deferred(DeferredFill::NearAlias));
        }
        let Some(direction) = rules::near_alias_link_direction(near_type) else {
            return Err(FillOutcome::Deferred(DeferredFill::NotBuilt));
        };
        let near = match self.filled.get(&near_alias) {
            Some(AliasContent::Ref(near)) => near,
            Some(_) => return Err(FillOutcome::Failed(FillFailure::NoMatch)),
            None => return Err(self.source_missing(near_alias)),
        };
        Ok(world
            .linked_candidates(near.key.as_str(), direction)
            .into_iter()
            .filter(|reference| {
                !self.alias.matching_ref_actors_only() || self.request.facts.is_actor(reference)
            })
            .collect())
    }

    /// Conditions only, on locations: every location in form key order.
    fn search_locations(&self) -> FillOutcome {
        if self.alias.matching_ref_in_loaded_area() || self.alias.matching_ref_closest() {
            return FillOutcome::Deferred(DeferredFill::NotBuilt);
        }
        for location in self.request.world.locations() {
            match self.verdict(Subject::Location(location)) {
                Verdict::Pass => {
                    return FillOutcome::Filled(AliasContent::Location(LocationKey::new(location)));
                }
                Verdict::Fail => {}
                Verdict::Unanswered(function) => {
                    return FillOutcome::Failed(FillFailure::NotPassed { function });
                }
            }
        }
        FillOutcome::Failed(FillFailure::NoMatch)
    }

    /// Whether an alias of this quest decided before holds the reference.
    /// Whether the reference is held by another alias of the quest and this alias may not share it.
    fn held_by_earlier_alias(&self, reference: &RefKey) -> bool {
        !self.alias.allow_reuse_in_quest() && self.used_in_quest(reference)
    }

    fn used_in_quest(&self, reference: &RefKey) -> bool {
        self.filled.values().any(|content| {
            content
                .references()
                .iter()
                .any(|held| &held.key == reference)
        })
    }

    /// The first candidate, in the given order, that may fill the alias and passes its
    /// conditions. A candidate whose conditions cannot be answered, and could pass with an
    /// answer, ends the search unanswered: it may be the one vanilla picks. When every candidate
    /// was skipped for its state, the first skip reason is the failure. Allow Reuse In Quest limits only searches: the data has
    /// forced and unique-actor aliases that repeat a reference of the same quest without it.
    fn first_reference(&self, candidates: Vec<RefKey>) -> FillOutcome {
        self.first_passing(
            candidates,
            |candidate| candidate,
            |key| self.script_ref(key),
        )
    }

    /// `first_reference` over candidates that may carry their own type: `key` names the
    /// reference a candidate is, `held` makes the content it fills the alias with.
    fn first_passing<C>(
        &self,
        candidates: Vec<C>,
        key: impl Fn(&C) -> &RefKey,
        held: impl Fn(C) -> ScriptRef,
    ) -> FillOutcome {
        let take = Take {
            limit: Some(1),
            skip_reused: true,
            check_state: true,
            skip_unanswered: false,
        };
        match self.scan(candidates, key, held, take) {
            Err(failure) => FillOutcome::Failed(failure),
            Ok(scanned) => match scanned.members.into_iter().next() {
                Some(member) => FillOutcome::Filled(AliasContent::Ref(member)),
                None => FillOutcome::Failed(scanned.first_skip.unwrap_or(FillFailure::NoMatch)),
            },
        }
    }

    /// The candidates, in the given order, that may fill the alias and pass its conditions, up to
    /// the limit. A candidate whose conditions cannot be answered, and could pass with an answer,
    /// ends the scan unanswered, because the first passing candidate is taken and an unknown
    /// earlier one could be it. A scan that takes every passing candidate (`skip_unanswered`)
    /// skips such a candidate instead: it is no member and no reason to stop, because a
    /// collection lists every passing candidate and an unknown one only leaves a gap. That is an engine choice for facts the
    /// simulation does not know, not a vanilla measurement; the skipped count is logged once.
    fn scan<C>(
        &self,
        candidates: Vec<C>,
        key: impl Fn(&C) -> &RefKey,
        held: impl Fn(C) -> ScriptRef,
        take: Take,
    ) -> Result<Scanned, FillFailure> {
        let mut scanned = Scanned {
            members: Vec::new(),
            first_skip: None,
        };
        let mut unanswered = 0_usize;
        for candidate in candidates {
            if take
                .limit
                .is_some_and(|limit| scanned.members.len() >= limit)
            {
                break;
            }
            let reference = key(&candidate).clone();
            // A location lists a reference twice (189 pairs in the data); a member is held once.
            if scanned.members.iter().any(|member| member.key == reference) {
                continue;
            }
            if take.skip_reused && self.held_by_earlier_alias(&reference) {
                continue;
            }
            if take.check_state
                && let Err(skip) = self.available(&reference)
            {
                scanned.first_skip.get_or_insert(skip);
                continue;
            }
            match self.verdict(Subject::Reference(reference.as_str())) {
                Verdict::Pass => scanned.members.push(held(candidate)),
                Verdict::Fail => {}
                Verdict::Unanswered(_) if take.skip_unanswered => unanswered += 1,
                Verdict::Unanswered(function) => return Err(FillFailure::NotPassed { function }),
            }
        }
        if unanswered > 0 {
            tracing::debug!(
                quest = %self.quest,
                alias = self.alias.alias_id,
                unanswered,
                "collection fill skipped candidates whose conditions cannot be answered"
            );
        }
        Ok(scanned)
    }

    /// What a collection alias holds: every candidate its fill type yields, in the order the fill
    /// yields them, up to the initial fill limit. A search that finds nothing is an empty
    /// collection, a valid fill unless [`rules::empty_collection_blocks`] says otherwise.
    fn collection_outcome(&self) -> FillOutcome {
        let limit = rules::collection_initial_fill_limit(self.alias.max_initial_fill);
        let search = Take {
            limit,
            skip_reused: true,
            check_state: true,
            skip_unanswered: false,
        };
        let members = match &self.alias.fill {
            AliasFill::None => return FillOutcome::Empty,
            AliasFill::Conditions => {
                let every_known_member = Take {
                    skip_unanswered: true,
                    ..search
                };
                self.reference_candidates()
                    .and_then(|candidates| self.members_of(candidates, every_known_member))
            }
            AliasFill::LocationAliasRef {
                location_alias,
                keyword,
                ref_type,
            } => self
                .location_alias_candidates(*location_alias, keyword.is_some(), ref_type)
                .and_then(|candidates| self.members_of(candidates, search)),
            AliasFill::UniqueActor { actor } => {
                let named = Take {
                    skip_reused: false,
                    ..search
                };
                self.members_of(self.unique_actor_placements(actor), named)
            }
            AliasFill::External { quest, alias } => self.external_members(quest, *alias, limit),
            AliasFill::Forced { reference } => one_member(self.fixed_reference(
                &RefKey::new(reference.as_str()),
                rules::forced_fill_checks_state(),
            )),
            AliasFill::FromEvent { event, data } => one_member(self.event_member_fill(
                event.as_deref(),
                data.as_deref(),
                AliasKind::Reference,
            )),
            AliasFill::NearAlias { alias, near_type } => self
                .near_alias_candidates(*alias, *near_type)
                .and_then(|candidates| self.members_of(candidates, search)),
            AliasFill::Create {
                object,
                alias,
                mode,
                level,
            } => Err(self.create(object, *alias, *mode, *level)),
            // A collection holds references, and no location is one.
            AliasFill::SpecificLocation { .. } | AliasFill::AliasLocation { .. } => {
                Err(FillOutcome::Failed(FillFailure::NoMatch))
            }
        };
        match members {
            Ok(members) if members.is_empty() && rules::empty_collection_blocks() => {
                FillOutcome::Failed(FillFailure::NoMatch)
            }
            Ok(members) => FillOutcome::Filled(AliasContent::Collection(members)),
            Err(outcome) => outcome,
        }
    }

    fn members_of(
        &self,
        candidates: Vec<RefKey>,
        take: Take,
    ) -> Result<Vec<ScriptRef>, FillOutcome> {
        self.scan(
            candidates,
            |candidate| candidate,
            |key| self.script_ref(key),
            take,
        )
        .map(|scanned| scanned.members)
        .map_err(FillOutcome::Failed)
    }

    /// What an alias of another quest holds now: a reference, or the references of a collection.
    /// A running quest with no state for the alias holds an empty collection there, because state
    /// keeps no empty alias and a collection may fill empty.
    fn external_members(
        &self,
        quest: &str,
        alias_id: u32,
        limit: Option<usize>,
    ) -> Result<Vec<ScriptRef>, FillOutcome> {
        let source = AliasKey::new(QuestKey::new(quest), alias_id);
        let source_state = self.request.states.get(source.quest());
        let held = source_state.and_then(|state| state.aliases.get(&alias_id));
        let candidates = match held {
            Some(content @ (AliasContent::Ref(_) | AliasContent::Collection(_))) => {
                content.references().to_vec()
            }
            Some(AliasContent::Location(_)) => {
                return Err(FillOutcome::Failed(FillFailure::NoMatch));
            }
            None if source_state.is_some_and(QuestState::is_running) => Vec::new(),
            None => {
                return Err(FillOutcome::Failed(FillFailure::SourceEmpty {
                    alias: source,
                }));
            }
        };
        let take = Take {
            limit,
            skip_reused: false,
            check_state: rules::external_fill_checks_state(),
            skip_unanswered: false,
        };
        self.scan(
            candidates,
            |candidate| &candidate.key,
            |candidate| candidate,
            take,
        )
        .map(|scanned| scanned.members)
        .map_err(FillOutcome::Failed)
    }
}

/// The one reference a single-reference fill gave a collection. A reference the alias may not
/// hold, or that fails its conditions, is no member; any other failure stays one.
fn one_member(outcome: FillOutcome) -> Result<Vec<ScriptRef>, FillOutcome> {
    match outcome {
        FillOutcome::Filled(AliasContent::Ref(member)) => Ok(vec![member]),
        FillOutcome::Failed(
            FillFailure::NoMatch
            | FillFailure::InitiallyDisabled
            | FillFailure::Dead
            | FillFailure::Reserved,
        ) => Ok(Vec::new()),
        other => Err(other),
    }
}

/// Where a created reference stands; the origin in no cell for an inventory placement in an
/// anchor the facts do not place.
#[derive(Default)]
struct Spot {
    cell: Option<String>,
    space: Option<Space>,
    position: [f64; 3],
}

/// How a scan takes candidates.
#[derive(Clone, Copy)]
struct Take {
    /// At most this many; `None`: every one that qualifies.
    limit: Option<usize>,
    /// Skip a reference an earlier alias of the quest holds, unless the alias allows reuse.
    skip_reused: bool,
    /// Skip a reference the alias may not hold by its state and reservation.
    check_state: bool,
    /// Skip a candidate whose conditions cannot be answered, instead of ending the scan.
    skip_unanswered: bool,
}

struct Scanned {
    members: Vec<ScriptRef>,
    /// Why the first candidate skipped for its state was skipped.
    first_skip: Option<FillFailure>,
}

/// The P3 filler: only what the data names outright. Kept for the real-install comparison of
/// fill outcomes before and after the data filler.
#[cfg(test)]
pub(crate) struct DirectFiller;

#[cfg(test)]
impl AliasFiller for DirectFiller {
    fn fill(&self, request: &FillRequest<'_>) -> Vec<AliasDecision> {
        request
            .quest
            .aliases_in_record_order()
            .into_iter()
            .map(|alias| {
                let outcome = match (&alias.fill, alias.kind) {
                    (AliasFill::None, _) => FillOutcome::Empty,
                    (_, AliasKind::Collection) => FillOutcome::Deferred(DeferredFill::NotBuilt),
                    (AliasFill::Forced { reference }, _) => {
                        let key = RefKey::new(reference.as_str());
                        FillOutcome::Filled(AliasContent::Ref(ScriptRef {
                            script_type: request.facts.of_placed(&key),
                            key,
                        }))
                    }
                    (AliasFill::SpecificLocation { location }, _) => FillOutcome::Filled(
                        AliasContent::Location(LocationKey::new(location.as_str())),
                    ),
                    (AliasFill::NearAlias { .. }, _) => {
                        FillOutcome::Deferred(DeferredFill::NearAlias)
                    }
                    _ => FillOutcome::Deferred(DeferredFill::NotBuilt),
                };
                AliasDecision {
                    alias_id: alias.alias_id,
                    outcome,
                }
            })
            .collect()
    }
}
