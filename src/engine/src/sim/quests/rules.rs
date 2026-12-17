//! Every quest rule the data does not settle, one function each. Each body is the first reading;
//! each is to measure against vanilla, and a measurement changes only the body.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use super::events::{AliasEventMember, ObjectiveFlags};
use super::keys::{RefKey, ScriptRef};
use super::world_facts::Space;
use crate::assets::db::quests::{LocationRefList, LogEntry, Quest, QuestCatalog};
use crate::assets::db::story_manager::{NodeQuest, StoryNode};
use crate::assets::types::terrain::CELL_SIZE;
use crate::sim::globals::ClockGlobal;

/// What `Start()` on a running quest answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SecondStart {
    /// `Ok(StartOutcome::AlreadyRunning)`: no change, and the caller reports success.
    Succeed,
    #[allow(dead_code, reason = "the other reading, until measured")]
    Fail,
}

/// What `SetCurrentStageID` does on a stopped quest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StoppedQuestStage {
    StartFirst,
    #[allow(dead_code, reason = "the other reading, until measured")]
    Refuse,
}

/// What `AddRef` of a reference the collection holds already does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CollectionDuplicate {
    Ignore,
    #[allow(dead_code, reason = "the other reading, until measured")]
    Append,
}

/// To measure: the order start-game quests start in at new game. First reading: priority
/// descending, then form key.
pub(crate) fn start_order(catalog: &QuestCatalog) -> Vec<&Quest> {
    let mut quests: Vec<&Quest> = catalog
        .quests
        .values()
        .filter(|quest| quest.start_game_enabled())
        .collect();
    quests.sort_by(|a, b| {
        b.priority
            .cmp(&a.priority)
            .then_with(|| a.form_key.cmp(&b.form_key))
    });
    quests
}

/// To measure: whether `Start()` on a running quest returns true. First reading: it does, and
/// changes nothing.
pub(crate) fn start_when_running() -> SecondStart {
    SecondStart::Succeed
}

/// To measure: whether a required alias the data cannot fill (fill type none) blocks the start.
/// First reading: no.
pub(crate) fn empty_required_alias_blocks() -> bool {
    false
}

/// To measure: the order of several startup stages. First reading: ascending, after `Started`
/// (the position is the body of the start commit).
pub(crate) fn startup_stage_order(quest: &Quest) -> Vec<u16> {
    quest
        .stages
        .values()
        .filter(|stage| stage.is_startup())
        .map(|stage| stage.index)
        .collect()
}

/// To measure: whether a start after a stop clears stages done, objectives and the end flags.
/// First reading: yes.
pub(crate) fn restart_progress() -> bool {
    true
}

/// To measure: whether `SetCurrentStageID` on a stopped quest starts it or fails. First reading:
/// it starts the quest first.
pub(crate) fn stage_on_stopped_quest() -> StoppedQuestStage {
    StoppedQuestStage::StartFirst
}

/// To measure: whether a stage the record does not define can be set. First reading: no.
pub(crate) fn undefined_stage_settable() -> bool {
    false
}

/// To measure: whether setting a done stage without Allow Repeated Stages is refused with no
/// effect at all. First reading: yes.
pub(crate) fn stage_repeat_refused(quest: &Quest, done: bool) -> bool {
    done && !quest.allow_repeated_stages()
}

/// To measure: whether a stage set below the current one becomes current. First reading: the
/// last set stage is current.
pub(crate) fn current_stage_after_set(_current: u16, set: u16) -> u16 {
    set
}

/// To measure: which passing log entry is shown and gives the complete or fail flag. First
/// reading: the first one in record order.
pub(crate) fn shown_log_entry<'a>(passed: &[&'a LogEntry]) -> Option<&'a LogEntry> {
    passed.first().copied()
}

/// To measure: whether completing or failing a quest (by log entry or `CompleteQuest`) stops it.
/// First reading: no; scripts call `Stop()` themselves.
pub(crate) fn completion_stops_quest() -> bool {
    false
}

/// To measure further (two quests): whether `Reset()` starts the quest again. Measured in job
/// `20261215-0324-quests_hud_named_reset`: console command `resetquest FFDiamondCity08` on a running
/// start-game enabled quest (0502AC) left it `Running` with stage 0 current and no stage done;
/// console commands `startquest 2Djam` then `resetquest 2Djam` on a running quest that is not
/// start-game enabled (08BB60) left it `Stopped` with stage 0 current and no stage done. Reading: a
/// quest restarts only if it was running and is start-game enabled. A reset of a stopped quest is
/// not measured.
pub(crate) fn restart_after_reset(quest: &Quest, was_running: bool) -> bool {
    was_running && quest.start_game_enabled()
}

/// To measure: whether `Reset()` acts on a run-once quest. First reading: yes.
pub(crate) fn reset_allowed(_quest: &Quest) -> bool {
    true
}

/// To measure inside `OnQuestInit`: `IsStarting()`. First reading: false, since a start finishes
/// inside the call.
pub(crate) fn is_starting_answer() -> bool {
    false
}

/// To measure inside `OnQuestShutdown`: `IsStopping()`. First reading: false, since a stop
/// finishes inside the call.
pub(crate) fn is_stopping_answer() -> bool {
    false
}

/// To measure: whether objective writes need a running quest. First reading: no.
pub(crate) fn objective_change_needs_running() -> bool {
    false
}

/// To measure: which objectives `CompleteAllObjectives` and `FailAllObjectives` touch. First
/// reading: the displayed ones not yet completed or failed, ascending.
pub(crate) fn all_objectives_scope(objectives: &BTreeMap<u16, ObjectiveFlags>) -> Vec<u16> {
    objectives
        .iter()
        .filter(|(_, flags)| flags.displayed && !flags.completed && !flags.failed)
        .map(|(&index, _)| index)
        .collect()
}

/// To measure: whether completing an objective that is not displayed displays it. First
/// reading: no.
pub(crate) fn complete_displays() -> bool {
    false
}

/// To measure: whether `ForceRefTo`, `ForceLocationTo` and `AddRef` need a running quest.
/// First reading: yes.
pub(crate) fn alias_change_needs_running() -> bool {
    true
}

/// To measure: whether `ForceRefTo` with the reference already held raises events. First
/// reading: no events; only the script type given last is kept.
pub(crate) fn force_same_reference_events() -> bool {
    false
}

/// To measure: `AddRef` of a reference the collection already holds. First reading: no event and
/// no new element; only the script type given last is kept.
pub(crate) fn collection_duplicates() -> CollectionDuplicate {
    CollectionDuplicate::Ignore
}

/// To measure: the order of a collection after `RemoveRef`. First reading: the gap closes and
/// the order of the rest is kept.
pub(crate) fn collection_remove(references: &mut Vec<ScriptRef>, index: usize) -> ScriptRef {
    references.remove(index)
}

/// To measure: which clock globals a script may set. First reading: `GameHour` and `TimeScale`.
pub(crate) fn clock_global_writable(global: ClockGlobal) -> bool {
    matches!(global, ClockGlobal::GameHour | ClockGlobal::TimeScale)
}

/// To measure: whether `SetValue` rounds on short and long globals. First reading: no rounding.
pub(crate) fn stored_global_value(value: f32) -> f32 {
    value
}

/// To measure: whether `GameMonth` counts from 0 or 1. First reading: the value the clock was
/// started from, read back unchanged.
pub(crate) fn game_month_value(clock_month: u8) -> f32 {
    f32::from(clock_month)
}

// Alias fills and the world facts they read.

/// To measure in vanilla: whether a forced reference is refused when it is initially disabled,
/// dead or reserved and the alias lacks the matching Allow flag, as every other reference fill
/// is. First reading: yes. The data does not decide it: 170 forced aliases name a reference that
/// starts hidden; 135 carry Allow Disabled, which argues the flag is needed for the check to
/// pass, and 33 (7 of them in start-game quests) do not, which argues the check is not applied
/// to forced aliases. 3 forced aliases name an actor that starts dead, 2 of them with Allow Dead.
/// With the rule on, those 33 aliases block their quest. Measure first on one of the 7
/// start-game quests.
///
/// Current reading: no. `MQ102`, the main quest the game runs after Vault 111, forces its
/// alias 47 to a reference that starts disabled and lacks Allow Disabled; with the check on,
/// `MQ102` could never start, which contradicts the game. So the check is not applied to forced
/// aliases until a vanilla measurement says otherwise.
pub(crate) fn forced_fill_checks_state() -> bool {
    false
}

/// To measure in vanilla: whether an external alias is refused a reference that is initially
/// disabled, dead or reserved when it lacks the matching Allow flag. First reading: no; the
/// source alias already passed its own checks, and its own quest's reservation is not another
/// quest's. Against it: 3 of the 376 external reference aliases name a source that reserves
/// without Allow Reserved of its own.
pub(crate) fn external_fill_checks_state() -> bool {
    false
}

/// To measure in vanilla: whether a from-event alias is refused an event reference that is
/// initially disabled, dead or reserved when it lacks the matching Allow flag. First reading:
/// yes, as every other fill that names a reference. Against it: the event's own actors (the
/// victim of a kill event, say) may be dead by the time the quest starts, and the engine knows
/// no death but Starts Dead, so only a flagged placement is ever refused.
pub(crate) fn from_event_fill_checks_state() -> bool {
    true
}

/// To measure in vanilla: whether an alias reads a story event whose code is not the alias's own.
/// First reading: no, the alias stays empty. The data cannot show it: all 991 from-event aliases
/// carry the code of their quest's own event node, and the Story Manager only starts a quest
/// under the node of its own code, so a mismatch is reachable only through the debug raise or a
/// script start that passes another event.
pub(crate) fn from_event_fills_across_event_codes() -> bool {
    false
}

/// To measure in vanilla: which references the data value `0x7FFFFFFF` of a from-event alias
/// takes. First reading: "any": the first of `R1`, `R2` that is present, unused by another alias
/// and passes the conditions, else (see [`any_event_member_falls_back_to_search`]) the first
/// world reference the conditions alone choose. The value sits on 439 aliases (ADIA 421, AHEL 18),
/// all reference aliases, only under the two events that have two actors, and every one carries
/// fill conditions (1 to 4, 324 of them one) that run on the candidate itself (run-on Subject):
/// `GetIsVoiceType` (426) 260 rows, `GetIsID` (72) 233, function 71 90, 161 17, the rest 7. The
/// data shows the value is no "R1 or R2": quests 1690AB, 1690B9 and 1690BE hold three required
/// any-member aliases, each a `GetIsID` on a different named actor, under an event that carries
/// two. Against the reading: the value could be an event participant the engine does not model
/// (the speaker of a scene), or the actor the player talks to. It is also the largest int, as an
/// unset index would be.
pub(crate) fn any_event_member_candidates() -> [AliasEventMember; 2] {
    [AliasEventMember::Ref1, AliasEventMember::Ref2]
}

/// To measure in vanilla: whether an any-member alias that no event participant fills searches
/// the world with its conditions. First reading: yes, as the three quests above need.
pub(crate) fn any_event_member_falls_back_to_search() -> bool {
    true
}

/// To measure in vanilla: how many references a collection alias takes when it fills at the
/// start. First reading: `max_initial_fill` above 0 is a cap, and 0 (or no value) is no cap, so
/// the alias takes every candidate. The data: all 554 collections carry a value, 278 of them 0.
/// The 0s sit on the fill types that find many references: 218 of 386 location alias references,
/// 14 of 23 conditions, 10 of 14 external, and all 11 near-alias; no create collection (80) has
/// one. `Workshops` of `WorkshopParent` is a conditions collection with 0, and vanilla holds 37
/// references in it when the game starts (measured in vanilla, job
/// `20261215-0054-quests_core_rerun`), which a "fill none initially" reading would not. Against it: those may come from the
/// quest's scripts, with the fill itself taking none.
pub(crate) fn collection_initial_fill_limit(max_initial_fill: Option<u32>) -> Option<usize> {
    max_initial_fill
        .filter(|&count| count > 0)
        .map(|count| count as usize)
}

/// To measure in vanilla: whether a collection alias that finds no reference fails its quest's
/// start as a reference alias that finds none does, when the alias is required. First reading: no,
/// an empty collection is a valid fill and scripts add to it later with `AddRef`. The data: 250
/// of the 554 collections are required, 153 of them location alias references; a collection that
/// blocked its quest whenever its location lists no reference of the type would block quests the
/// game starts, and a collection is a set that has no one-reference answer to be missing.
pub(crate) fn empty_collection_blocks() -> bool {
    false
}

/// To measure: whether a unique-actor alias counts the placements of the actor that start
/// disabled. First reading: yes, so an actor placed twice is ambiguous even when one placement
/// starts disabled.
pub(crate) fn unique_actor_counts_disabled() -> bool {
    true
}

/// To measure: the locations whose keywords `LocationHasKeyword` reads. First reading: the
/// location's own keywords only, none of its ancestors'. Run on a reference, the function reads
/// the location the reference is in now (the reading `Workshops` of `WorkshopParent` needs: its
/// candidates are workbench references); Mutagen 0.50.1 names the function but documents no
/// subject, so this is unmeasured.
pub(crate) fn location_keyword_scope(location: &str) -> [&str; 1] {
    [location]
}

/// To measure: whether `LocationHasRefType` is true. First reading: some reference of the type is
/// found by the location search order, so the descendants' lists count.
pub(crate) fn location_has_ref_type(found: &[RefKey]) -> bool {
    !found.is_empty()
}

/// To measure: whether an `IsLinkedTo` that names no keyword matches any link to the target.
/// First reading: no; it matches only a link that has no keyword either. The alias conditions
/// always name a keyword (2272 of 2272), so only other tables can tell.
pub(crate) fn link_keyword_matches(link: Option<&str>, asked: Option<&str>) -> bool {
    link == asked
}

/// To measure: what `GetIsID` compares. First reading: the base form of the reference, not the
/// reference itself.
pub(crate) fn is_id_subject<'a>(base: &'a str, _reference: &str) -> &'a str {
    base
}

/// To measure: the locations a search for a reference type in a location covers, in order.
/// First reading: the location, then its descendants breadth first, children in form key order.
/// A parent's static list does not repeat its children's entries, so a search of the location
/// alone would never find a marker that stands in a child. `LocationHasRefType` reads the same
/// order, so a change here moves that answer too.
pub(crate) fn location_search_order(
    location: &str,
    children: impl Fn(&str) -> Vec<String>,
) -> Vec<String> {
    let mut order = vec![location.to_owned()];
    let mut seen: HashSet<String> = HashSet::from([location.to_owned()]);
    let mut next = 0;
    while let Some(current) = order.get(next).cloned() {
        let mut found = children(&current);
        found.sort();
        found.retain(|child| seen.insert(child.clone()));
        order.extend(found);
        next += 1;
    }
    order
}

/// To measure: the location a location list names a reference at. First reading: a unique list
/// names it directly; a persistent list names a cell there, so the reference is at the list's
/// own location.
pub(crate) fn listed_location<'a>(
    list: LocationRefList,
    owner: &'a str,
    at_location: Option<&'a str>,
) -> &'a str {
    match (list, at_location) {
        (LocationRefList::Unique, Some(at)) => at,
        _ => owner,
    }
}

/// To measure: a reference's current location before it moves. First reading: the location a
/// persistent or unique list names it at (its editor location), else the location of its cell
/// (`location_cell_of_reference`).
pub(crate) fn reference_location<'a>(
    listed: Option<&'a str>,
    cell_location: Option<&'a str>,
) -> Option<&'a str> {
    listed.or(cell_location)
}

/// The exterior grid cell a position lies in.
pub(crate) fn grid_cell_at(position: [f64; 3]) -> (i32, i32) {
    let cell_units = f64::from(CELL_SIZE);
    (
        (position[0] / cell_units).floor() as i32,
        (position[1] / cell_units).floor() as i32,
    )
}

/// Measured (vanilla console run, job `20261215-0731-quests_ref_locations`, prediction sealed
/// beforehand, `LocationHasKeyword 083C9A`): the location of a reference is the location of its
/// cell. A reference stored in a worldspace's persistent cell takes the location of the exterior
/// cell of that worldspace at its own grid position. Persistent references `0E4DCB` (Covenant)
/// and `193EB6` (Warwick) read 1, `191D5F` (a location without the keyword) read 0; the interior
/// controls `0ADED3` read 1 and `035C57` read 0. The reading "the persistent cell's own
/// location" predicted 0 for the first two and is refuted.
///
/// Returns the cell whose location the reference has; `None` when it has none or it is unknown:
/// the persistent cell's worldspace holds no exterior cell at the position, the persistent cell
/// names no worldspace, or the reference has no position. The measurement refuted the persistent
/// cell's own location, so none of these falls back to it.
///
/// Open, not decided here:
/// - whether a keyword on a parent location counts for the reference;
/// - what a grid cell without a location means: the worldspace's location may apply (a
///   `GetIsEditorLocation` read 1 in a case with no explanation, and that function had no
///   negative control), this rule gives no location;
/// - a per-reference location override (XLCN on a placed actor) is not extracted by the installer;
/// - `encounter_zones.location` is empty in the database although the plugin fills most zones
///   (installer extraction defect).
pub(crate) fn location_cell_of_reference<'a>(
    own_cell: &'a str,
    kind: CellKind<'_>,
    position: Option<[f64; 3]>,
    exterior_cell: impl FnOnce(&str, (i32, i32)) -> Option<&'a str>,
) -> Option<&'a str> {
    match kind {
        CellKind::Ordinary => Some(own_cell),
        CellKind::Persistent { worldspace } => exterior_cell(worldspace?, grid_cell_at(position?)),
    }
}

/// What a cell is for the location of the references stored in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CellKind<'a> {
    Ordinary,
    /// A worldspace persistent cell; `None` when the database names no worldspace for it.
    Persistent {
        worldspace: Option<&'a str>,
    },
}

/// To measure: which references a search that is not limited to the loaded area can find. First
/// reading: the persistent references and the player, which the engine keeps loaded; the
/// others exist only while their cell is loaded.
pub(crate) fn searchable_outside_loaded_area(persistent: bool) -> bool {
    persistent
}

/// Which way a near-alias fill follows links from the near alias's reference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LinkDirection {
    /// The references the near reference links to (`LinkedRef`).
    ToTargets,
    /// The references that link to the near reference (`LinkedFrom`).
    FromSources,
}

/// The direction of ALNT, from Mutagen 0.50.1 `FindMatchingRefNearAlias.TypeEnum` (`LinkedFrom` =
/// 0, `LinkedRef` = 1). The data reads `LinkedFrom` as sources: 2,270 aliases take type 0 with the
/// condition "`IsLinkedTo` the near alias" run on the candidate, and in `placed_linked_refs` the
/// targets of keyword `02E006` (the Workshop references) never link back to their sources, so
/// following the near reference's own links would find nothing for them. `LinkedRef` is read from
/// its name and one data check: quest 047917 aliases 40 and 90 (near forced ref 05674C) carry
/// `HasRefType` 24592E, which one forward link target holds and no source holds, so only the
/// forward reading can fill them. Still to measure: the order among several candidates. An
/// unnamed type has no reading.
pub(crate) fn near_alias_link_direction(near_type: Option<u32>) -> Option<LinkDirection> {
    match near_type? {
        0 => Some(LinkDirection::FromSources),
        1 => Some(LinkDirection::ToTargets),
        _ => None,
    }
}

/// To measure in vanilla: the order a near-alias fill tries the references that link to the near
/// reference. First reading: form key order. The data holds no order for them.
pub(crate) fn link_sources_order(mut sources: Vec<RefKey>) -> Vec<RefKey> {
    sources.sort();
    sources
}

/// Where a reference stands: its space and position in Bethesda units.
pub(crate) type Placement<'a> = (&'a Space, [f64; 3]);

/// To measure: the order of matches for an alias with Matching Ref Closest. First reading: the
/// references in the anchor's space by straight-line distance, then the rest in their search
/// order; ties keep the search order.
pub(crate) fn closest_first(
    anchor: Placement<'_>,
    candidates: Vec<(RefKey, Option<Placement<'_>>)>,
) -> Vec<RefKey> {
    let (anchor_space, anchor_position) = anchor;
    let distance = |position: [f64; 3]| {
        position
            .iter()
            .zip(anchor_position)
            .map(|(a, b)| (a - b) * (a - b))
            .sum::<f64>()
    };
    let (mut near, far): (Vec<_>, Vec<_>) = candidates
        .into_iter()
        .partition(|(_, placement)| placement.is_some_and(|(space, _)| space == anchor_space));
    near.sort_by(|(_, a), (_, b)| {
        let at = |placement: &Option<Placement<'_>>| placement.map_or(0.0, |(_, p)| distance(p));
        at(a).total_cmp(&at(b))
    });
    near.into_iter().chain(far).map(|(key, _)| key).collect()
}

/// To measure: which template an NPC takes a group of traits from when it uses a template for
/// them. First reading: the template actor named for that group, else the default template; with
/// neither, the NPC keeps its own traits.
pub(crate) fn template_actor<'a>(
    slot: Option<&'a str>,
    default: Option<&'a str>,
) -> Option<&'a str> {
    slot.or(default)
}

/// To measure: whether a negative faction rank is a membership `GetInFaction` counts. First
/// reading: no; 639 of the NPC faction rows have a negative rank.
pub(crate) fn faction_member(rank: i64) -> bool {
    rank >= 0
}

// The Story Manager rules. The data stores the flags and numbers; what they do is not in it.

/// To measure: whether `Random` on a node puts its children, or a quest node's quests, in uniform
/// random order. First reading: yes, a Fisher-Yates shuffle of the whole list; without the flag
/// the order is the sibling or record order.
pub(crate) fn random_order<T>(random: bool, items: &mut [T], mut roll: impl FnMut(usize) -> usize) {
    if !random {
        return;
    }
    for last in (1..items.len()).rev() {
        items.swap(last, roll(last + 1));
    }
}

/// To measure: whether a quest started below a node uses up the event, so that the nodes after it
/// are not tried. First reading: it does unless the quest node has `SharesEvent`.
pub(crate) fn start_consumes_event(node: &StoryNode) -> bool {
    !node.shares_event()
}

/// To measure: how many quests a quest node starts for one event. First reading: the node's
/// `max_quests_to_run` when `NumQuestsToRun` is set, else one.
pub(crate) fn quests_to_run(node: &StoryNode) -> usize {
    if node.has_num_quests_to_run() {
        node.max_quests_to_run as usize
    } else {
        1
    }
}

/// The quests a quest node may start next, and whether this pool begins a new round.
pub(crate) struct RepeatPool<'a> {
    pub(crate) quests: Vec<&'a NodeQuest>,
    pub(crate) new_round: bool,
}

/// To measure: what `DoAllBeforeRepeating` does. First reading: a quest the node has started is
/// not offered again until every quest of the node has been started once, which begins a new
/// round. Without the flag every quest is always offered. A round that has quests left but none
/// of them can start is restarted by [`restarts_round_when_remainder_cannot_start`].
pub(crate) fn repeat_pool<'a>(
    node: &'a StoryNode,
    started_this_round: &BTreeSet<String>,
) -> RepeatPool<'a> {
    if !node.do_all_before_repeating() {
        return RepeatPool {
            quests: node.quests.iter().collect(),
            new_round: false,
        };
    }
    let remaining: Vec<&NodeQuest> = node
        .quests
        .iter()
        .filter(|entry| !started_this_round.contains(&entry.quest))
        .collect();
    if remaining.is_empty() {
        return RepeatPool {
            quests: node.quests.iter().collect(),
            new_round: true,
        };
    }
    RepeatPool {
        quests: remaining,
        new_round: false,
    }
}

/// To measure: whether a `DoAllBeforeRepeating` node whose remaining quests all fail to start
/// begins a new round, so that the quests it already started are offered again. First reading:
/// yes; otherwise one quest that can never start (an alias the engine cannot fill, a failing
/// quest condition) would keep every started quest of the node out of reach for good.
pub(crate) fn restarts_round_when_remainder_cannot_start() -> bool {
    true
}

/// The quests of a node the current round has started, offered again when the round restarts.
pub(crate) fn round_restart_pool<'a>(
    node: &'a StoryNode,
    started_this_round: &BTreeSet<String>,
) -> Vec<&'a NodeQuest> {
    node.quests
        .iter()
        .filter(|entry| started_this_round.contains(&entry.quest))
        .collect()
}

/// To measure: whether a node's limit on concurrent quests is reached. First reading: when the
/// limit is not 0 and that many quests started through the node or below it are running.
pub(crate) fn concurrent_limit_reached(max_concurrent: u32, running: usize) -> bool {
    max_concurrent != 0 && running >= max_concurrent as usize
}

/// To measure: the unit of the stored reset hours (game hours or real hours). First reading: game
/// hours, as the stored values 24, 288, 576 and 4320 are whole days.
pub(crate) fn reset_in_game_hours(stored: f32) -> f64 {
    f64::from(stored)
}

/// To measure: from when the reset hours count, and which value applies. First reading: from the
/// game time the node last started the quest, with the quest's own value before the node's; with
/// neither, a start is never held back.
pub(crate) fn reset_elapsed(
    last_start: Option<f64>,
    quest_hours: Option<f32>,
    node_hours: Option<f32>,
    now: f64,
) -> bool {
    let (Some(last_start), Some(stored)) = (last_start, quest_hours.or(node_hours)) else {
        return true;
    };
    now >= last_start + reset_in_game_hours(stored)
}

/// To measure: whether the quest's own event conditions (`quest_event_conditions`) are checked when
/// a story event starts it, with the player as subject. First reading: yes.
pub(crate) fn quest_event_conditions_apply() -> bool {
    true
}

/// To measure: whether a story start of a quest that already runs counts as a start. First
/// reading: no, the quest is skipped.
pub(crate) fn running_quest_counts_as_started() -> bool {
    false
}

/// To measure: whether an event member the event does not carry (no location, no second
/// reference) reads as the null form, so that `GetEventData` answers 0 for it. First reading: yes.
/// The data's `== 0` conditions on `L1` and `L2` of `CLOC` mean "is not X" and would never pass
/// for a place without a location, which most places are.
pub(crate) fn absent_event_member_reads_as_nothing() -> bool {
    true
}

/// To measure: whether `WarnIfNoChildQuestStarted` does more than log. First reading: it only
/// logs, when the walk of the node started nothing.
pub(crate) fn warns_when_no_child_quest_started(node: &StoryNode) -> bool {
    node.warns_if_no_child_quest_started()
}

/// To measure: whether the first place the engine reports after the new game began raises a
/// change of location. First reading: no, there is no earlier place to change from.
pub(crate) fn first_place_raises_change_location() -> bool {
    false
}

/// To measure: the acquire type (`V1`) of an item added to the player. The data tests it on the
/// `AIPL` nodes of `CA_Stealing` and `CA_PickPocket` (1 and 3), which the engine has no
/// occurrence for. First reading: 0, a value no data condition tests, for every pickup.
pub(crate) fn acquire_type_of_pickup() -> i32 {
    0
}

/// To measure: the remove type (`V1`) of an item removed from the player. The data tests it on
/// the `REMP` nodes `CA_DropUsefulItem` (4) and `CA_DrinkOrChems` (2); only the names say which
/// is the drop. First reading: 4.
pub(crate) fn remove_type_of_drop() -> i32 {
    4
}

/// To measure: the second integer (`V2`) of an item event. The data tests it once, on the `REMP`
/// node `CA_DropUsefulItem` (at least 50). First reading: the count of units.
pub(crate) fn item_event_second_value(count: u32) -> i32 {
    i32::try_from(count).unwrap_or(i32::MAX)
}

/// To measure: whether `GetEventData` with the form function (0) on a location member (`L1`,
/// `L2`) matches the location itself only, or also its descendants as `GetInCurrentLocation`
/// does. The data tests 27 and 18 node rows and 4 quest rows this way. First reading: the
/// location itself only.
pub(crate) fn event_location_is(member: &str, wanted: &str) -> bool {
    member == wanted
}

/// To measure: what a run-on of the event data (7) with a member named in the third parameter
/// (`R1`, `R2`) does to `GetEventData`, which already names its own member in the first
/// parameter. The data has 3 node rows with `R1` on a location member and 2 with `R2` on `F1`.
/// First reading: the condition is unanswered rather than read as the plain condition; a run-on
/// naming no member (-1) is the plain condition.
pub(crate) fn event_data_ignores_run_on_member() -> bool {
    false
}

/// To measure: the base a create-reference alias gives its reference when the object is a leveled
/// list (14 item lists and 1 NPC list in the data). First reading: the list itself. Vanilla may
/// roll one entry of the list, by chance or by the player's level.
pub(crate) fn created_base(object: &str) -> &str {
    object
}

/// To measure: whether a reference an alias created outlives its quest. First reading: no. It is
/// deleted when the quest stops, unless another alias still holds it. No alias flag in the data
/// says otherwise.
pub(crate) fn created_reference_survives_stop() -> bool {
    false
}
