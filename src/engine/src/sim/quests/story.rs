//! The Story Manager dispatch: an event walks down the tree of its code, the node conditions pick
//! the branches, and a quest node starts its quests with the event attached. What the flags and
//! numbers of the nodes mean is not in the data; each reading is a function in `rules.rs`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use super::errors::{AliasFillCause, DeferredFill, StartError, StartOutcome};
use super::events::StoryEvent;
use super::keys::{AliasKey, QuestKey};
use super::rules;
use super::script_vars::ScriptContext;
use super::state::QuestState;
use super::{QuestSystem, WorldInputs};
use crate::assets::db::conditions::Condition;
use crate::assets::db::quests::QuestCatalog;
use crate::assets::db::story_manager::{NodeQuest, StoryManagerTree, StoryNode, StoryNodeKind};
use crate::conditions::{EventMember, RunOn, Subject, evaluate_on};
use crate::utils::warn_once;

/// What a story event started.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StoryOutcome {
    /// In the order the quests started.
    pub started: Vec<QuestKey>,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum StoryError {
    /// The database has no Story Manager tables or none was installed: no event starts a quest.
    #[error("no Story Manager is installed")]
    NoStoryManager,
}

/// Why a node or a quest did not start anything for the event.
#[derive(Clone, Debug, PartialEq)]
pub enum BlockedBy {
    ConditionsFailed,
    /// A condition the engine cannot answer yet keeps the list from passing; its function id.
    ConditionsUnanswered {
        function: u16,
    },
    ConcurrentLimit,
    ResetPending,
    UnknownQuest,
    AlreadyRunning,
    StartFailed(StartError),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Blocked {
    /// The node that stopped, by form key.
    pub node: String,
    /// The quest it stopped, for a quest node's quest.
    pub quest: Option<QuestKey>,
    pub by: BlockedBy,
}

/// What one dispatch did, with what stopped each node it reached.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StoryReport {
    /// In the order the quests started.
    pub started: Vec<QuestKey>,
    /// In the order the walk met them.
    pub blocked: Vec<Blocked>,
    /// Quests the walk met already running and counted as started, see
    /// `rules::running_quest_counts_as_started`.
    pub already_running: Vec<QuestKey>,
    /// Optional aliases of the started quests that wait for the event's own member, which the
    /// engine does not fill yet.
    pub deferred_from_event: Vec<AliasKey>,
}

impl StoryReport {
    pub fn outcome(&self) -> StoryOutcome {
        StoryOutcome {
            started: self.started.clone(),
        }
    }
}

/// The tree and what dispatches left behind. Like the quest state it is not saved.
#[derive(Default)]
pub(super) struct StoryState {
    tree: Option<Arc<StoryManagerTree>>,
    /// Game hours of the last start, by node and quest.
    last_started: BTreeMap<(String, String), f64>,
    /// The quests a `DoAllBeforeRepeating` node started in its current round.
    round: BTreeMap<String, BTreeSet<String>>,
    /// The quests started through a node or below it.
    started_through: BTreeMap<String, BTreeSet<QuestKey>>,
    roll_state: u64,
    /// Whether the engine raises story events by itself: from the new game on.
    engine_events_open: bool,
}

impl StoryState {
    pub(super) fn with_tree(tree: Arc<StoryManagerTree>) -> Self {
        Self {
            tree: Some(tree),
            ..Self::default()
        }
    }

    /// Forgets what dispatches left behind and keeps the tree.
    pub(super) fn forget_history(&mut self) {
        *self = Self {
            tree: self.tree.take(),
            ..Self::default()
        };
    }

    /// A number below `bound` from a splitmix64 sequence, so a dispatch is repeatable.
    fn roll(&mut self, bound: usize) -> usize {
        self.roll_state = self.roll_state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut mixed = self.roll_state;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        mixed ^= mixed >> 31;
        usize::try_from(mixed % bound.max(1) as u64).unwrap_or(0)
    }
}

impl QuestSystem {
    /// Replaces the tree and forgets what earlier events started.
    pub(crate) fn install_story_manager(&mut self, tree: Arc<StoryManagerTree>) {
        self.story = StoryState::with_tree(tree);
    }

    /// From now on the engine's own occurrences raise story events.
    pub(crate) fn open_engine_story_events(&mut self) {
        self.story.engine_events_open = true;
    }

    pub(crate) fn engine_story_events_open(&self) -> bool {
        self.story.engine_events_open
    }

    /// Walks the tree of the event's code and starts the quests it picks. Evaluates conditions
    /// through `scripts`; a condition that cannot be answered counts as not passed.
    pub(crate) fn raise_story_event(
        &mut self,
        event: &StoryEvent,
        world: &WorldInputs<'_>,
        scripts: &ScriptContext<'_>,
    ) -> Result<StoryReport, StoryError> {
        let tree = self.story.tree.clone().ok_or(StoryError::NoStoryManager)?;
        let catalog = Arc::clone(&self.catalog);
        let mut dispatch = Dispatch {
            system: self,
            tree: &tree,
            catalog: &catalog,
            event,
            world,
            scripts,
            path: Vec::new(),
            report: StoryReport::default(),
        };
        for root in tree.event_nodes(event.code.0) {
            if dispatch.walk(root).consumed {
                break;
            }
        }
        Ok(dispatch.report)
    }
}

/// What walking a node achieved.
#[derive(Clone, Copy, Default)]
struct Walked {
    started: bool,
    /// A start used up the event, so the nodes after it are not tried.
    consumed: bool,
}

struct Dispatch<'a> {
    system: &'a mut QuestSystem,
    tree: &'a StoryManagerTree,
    catalog: &'a QuestCatalog,
    event: &'a StoryEvent,
    world: &'a WorldInputs<'a>,
    scripts: &'a ScriptContext<'a>,
    /// The nodes from the event node down to the one being walked.
    path: Vec<String>,
    report: StoryReport,
}

impl<'a> Dispatch<'a> {
    fn walk(&mut self, node: &'a StoryNode) -> Walked {
        if !self.passes(node, None, &node.conditions) {
            return Walked::default();
        }
        if self.concurrent_limit_reached(node) {
            return self.block(node, None, BlockedBy::ConcurrentLimit);
        }
        self.path.push(node.form_key.clone());
        let walked = match node.kind {
            StoryNodeKind::Quest => self.run_quest_node(node),
            StoryNodeKind::Event(_) | StoryNodeKind::Branch => self.walk_children(node),
        };
        self.path.pop();
        if !walked.started && rules::warns_when_no_child_quest_started(node) {
            warn_once(&format!("quests: story node {}", node.form_key), || {
                format!(
                    "quests: story node {} started no quest for event {}",
                    node.label(),
                    String::from_utf8_lossy(&self.event.code.0)
                )
            });
        }
        walked
    }

    fn walk_children(&mut self, node: &'a StoryNode) -> Walked {
        let tree = self.tree;
        let mut children: Vec<&'a StoryNode> = tree.children_of(&node.form_key).collect();
        self.shuffle(node.random(), &mut children);
        let mut total = Walked::default();
        for child in children {
            let walked = self.walk(child);
            total.started |= walked.started;
            if walked.consumed {
                total.consumed = true;
                break;
            }
        }
        total
    }

    fn run_quest_node(&mut self, node: &'a StoryNode) -> Walked {
        let round = self
            .system
            .story
            .round
            .get(&node.form_key)
            .cloned()
            .unwrap_or_default();
        let pool = rules::repeat_pool(node, &round);
        if pool.new_round {
            self.system.story.round.remove(&node.form_key);
        }
        let mut started = self.start_quests(node, pool.quests);
        if started == 0 && !pool.new_round && rules::restarts_round_when_remainder_cannot_start() {
            let again = rules::round_restart_pool(node, &round);
            if !again.is_empty() {
                self.system.story.round.remove(&node.form_key);
                started = self.start_quests(node, again);
            }
        }
        Walked {
            started: started > 0,
            consumed: started > 0 && rules::start_consumes_event(node),
        }
    }

    /// How many of the quests started, in the node's order for the event.
    fn start_quests(&mut self, node: &'a StoryNode, mut quests: Vec<&'a NodeQuest>) -> usize {
        self.shuffle(node.random(), &mut quests);
        let wanted = rules::quests_to_run(node);
        let mut started = 0;
        for entry in quests {
            if started >= wanted {
                break;
            }
            if started > 0 && self.concurrent_limit_reached(node) {
                self.block(node, None, BlockedBy::ConcurrentLimit);
                break;
            }
            if self.try_start(node, entry) {
                started += 1;
            }
        }
        started
    }

    /// Whether the quest counts as started for this node.
    fn try_start(&mut self, node: &StoryNode, entry: &NodeQuest) -> bool {
        let key = QuestKey::new(entry.quest.as_str());
        let now = self.world.clock.total_hours();
        let last = self
            .system
            .story
            .last_started
            .get(&(node.form_key.clone(), entry.quest.clone()))
            .copied();
        if !rules::reset_elapsed(last, entry.hours_until_reset, node.hours_until_reset, now) {
            return self.block_quest(node, &key, BlockedBy::ResetPending);
        }
        let Some(quest) = self.catalog.quest(&entry.quest) else {
            return self.block_quest(node, &key, BlockedBy::UnknownQuest);
        };
        let running = self
            .system
            .states
            .get(&key)
            .is_some_and(QuestState::is_running);
        if running && !rules::running_quest_counts_as_started() {
            return self.block_quest(node, &key, BlockedBy::AlreadyRunning);
        }
        if rules::quest_event_conditions_apply()
            && !self.passes(node, Some(&key), &quest.event_conditions)
        {
            return false;
        }
        match self
            .system
            .start(&key, Some(self.event.clone()), self.world, self.scripts)
        {
            Ok(StartOutcome::Started) => {
                self.record_deferred_fills(&key);
                self.record_start(node, &key, now);
                self.report.started.push(key);
                true
            }
            Ok(StartOutcome::AlreadyRunning) => {
                self.record_start(node, &key, now);
                self.report.already_running.push(key);
                true
            }
            Err(error) => self.block_quest(node, &key, BlockedBy::StartFailed(error)),
        }
    }

    fn record_start(&mut self, node: &StoryNode, quest: &QuestKey, now: f64) {
        let story = &mut self.system.story;
        story
            .last_started
            .insert((node.form_key.clone(), quest.as_str().to_owned()), now);
        if node.do_all_before_repeating() {
            story
                .round
                .entry(node.form_key.clone())
                .or_default()
                .insert(quest.as_str().to_owned());
        }
        for through in &self.path {
            story
                .started_through
                .entry(through.clone())
                .or_default()
                .insert(quest.clone());
        }
    }

    fn record_deferred_fills(&mut self, quest: &QuestKey) {
        let Some(state) = self.system.states.get(quest) else {
            return;
        };
        let deferred = state.unfilled_optional.iter().filter(|(_, cause)| {
            **cause == AliasFillCause::Deferred(DeferredFill::FromEvent)
        });
        self.report.deferred_from_event.extend(
            deferred.map(|(alias_id, _)| AliasKey::new(quest.clone(), *alias_id)),
        );
    }

    fn concurrent_limit_reached(&self, node: &StoryNode) -> bool {
        let running = self
            .system
            .story
            .started_through
            .get(&node.form_key)
            .map_or(0, |quests| {
                quests
                    .iter()
                    .filter(|quest| {
                        self.system
                            .states
                            .get(quest)
                            .is_some_and(QuestState::is_running)
                    })
                    .count()
            });
        rules::concurrent_limit_reached(node.max_concurrent_quests, running)
    }

    /// Whether the conditions pass for the event; a failure is reported against the node, or
    /// against the quest when `quest` is set.
    fn passes(
        &mut self,
        node: &StoryNode,
        quest: Option<&QuestKey>,
        conditions: &[Condition],
    ) -> bool {
        let evaluation = {
            let view = self.system.condition_view(self.world, self.scripts);
            evaluate_on(conditions, &view, &EventRunOn(self.event))
        };
        if evaluation.passed {
            return true;
        }
        let by = match evaluation.unanswered.first() {
            Some(first) if evaluation.could_pass => {
                let function = first.function;
                warn_once(
                    &format!("quests: story node {} {function}", node.form_key),
                    || {
                        format!(
                            "quests: a condition of story node {} counts as not passed: {}",
                            node.label(),
                            first.error
                        )
                    },
                );
                BlockedBy::ConditionsUnanswered { function }
            }
            _ => BlockedBy::ConditionsFailed,
        };
        self.report.blocked.push(Blocked {
            node: node.form_key.clone(),
            quest: quest.cloned(),
            by,
        });
        false
    }

    fn block(&mut self, node: &StoryNode, quest: Option<&QuestKey>, by: BlockedBy) -> Walked {
        self.report.blocked.push(Blocked {
            node: node.form_key.clone(),
            quest: quest.cloned(),
            by,
        });
        Walked::default()
    }

    fn block_quest(&mut self, node: &StoryNode, quest: &QuestKey, by: BlockedBy) -> bool {
        self.block(node, Some(quest), by);
        false
    }

    fn shuffle<T>(&mut self, random: bool, items: &mut [T]) {
        rules::random_order(random, items, |bound| self.system.story.roll(bound));
    }
}

/// The event as the thing conditions run on: the player is the subject, and `GetEventData` and
/// the event run-on read the members.
struct EventRunOn<'a>(&'a StoryEvent);

impl RunOn for EventRunOn<'_> {
    fn subject(&self) -> Option<Subject<'_>> {
        None
    }

    fn alias(&self, _alias_id: u32) -> Option<Subject<'_>> {
        None
    }

    fn event_location_is(&self, member: &str, wanted: &str) -> bool {
        rules::event_location_is(member, wanted)
    }

    fn event_data_ignores_run_on_member(&self) -> bool {
        rules::event_data_ignores_run_on_member()
    }

    fn event_member(&self, member: [u8; 2]) -> Option<EventMember<'_>> {
        let event = self.0;
        let held = match &member {
            b"K1" => event.k1.as_deref().map(EventMember::Keyword),
            b"L1" => event.l1.as_ref().map(|l| EventMember::Location(l.as_str())),
            b"L2" => event.l2.as_ref().map(|l| EventMember::Location(l.as_str())),
            b"R1" => event
                .r1
                .as_ref()
                .map(|r| EventMember::Reference(r.key.as_str())),
            b"R2" => event
                .r2
                .as_ref()
                .map(|r| EventMember::Reference(r.key.as_str())),
            b"F1" => event.f1.as_ref().map(|f| EventMember::Form(f.key.as_str())),
            b"V1" => event.v1.map(EventMember::Value),
            b"V2" => event.v2.map(EventMember::Value),
            _ => return None,
        };
        held.or_else(|| {
            rules::absent_event_member_reads_as_nothing().then_some(EventMember::Absent)
        })
    }
}
