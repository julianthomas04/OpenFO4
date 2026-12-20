//! Quests (QUST) as plain data: stages, log entries, objectives, aliases and every condition list,
//! plus the location reference lists and placed reference types the alias fills read.
//! Flags stay raw integers; the accessors name only the bits the quest system acts on. Running a
//! quest belongs to the simulation, not to this module.

use std::collections::{BTreeMap, HashMap};

use anyhow::Context;
use rusqlite::Connection;

use crate::assets::db::conditions::{Condition, load_conditions};
use crate::assets::db::rows::{collect_rows, flag, narrow, required};
use crate::assets::db::scenes::SceneCatalog;
use crate::assets::db::schema::DbSchema;

/// Quest flag: the quest starts when a new game starts.
const QUEST_START_GAME_ENABLED: u32 = 0x1;
/// Quest flag: a stage may be set again after it was done.
const QUEST_ALLOW_REPEATED_STAGES: u32 = 0x8;
/// Quest flag: the quest cannot start a second time once it ended.
const QUEST_RUN_ONCE: u32 = 0x100;

/// Stage flag: the stage runs when the quest starts.
const STAGE_STARTUP: u32 = 0x2;
/// Stage flag: the stage runs when the quest stops.
const STAGE_SHUTDOWN: u32 = 0x4;

/// Log entry flag: setting the stage with this entry completes the quest.
const LOG_ENTRY_COMPLETES_QUEST: u32 = 0x1;
/// Log entry flag: setting the stage with this entry fails the quest.
const LOG_ENTRY_FAILS_QUEST: u32 = 0x2;

/// Alias flag: the filled reference or location is reserved while the quest runs.
const ALIAS_RESERVES: u32 = 0x1;
/// Alias flag: the quest starts even when the alias stays empty.
const ALIAS_OPTIONAL: u32 = 0x2;
/// Alias flag: a reference another alias of the same quest holds may fill this one too.
const ALIAS_ALLOW_REUSE_IN_QUEST: u32 = 0x8;
/// Alias flag: a dead actor may fill the alias.
const ALIAS_ALLOW_DEAD: u32 = 0x10;
/// Alias flag: a matching reference must stand in the loaded area.
const ALIAS_MATCHING_REF_IN_LOADED_AREA: u32 = 0x20;
/// Alias flag: a reference disabled in the world may fill the alias.
const ALIAS_ALLOW_DISABLED: u32 = 0x80;
/// Alias flag: a reference reserved by another quest may fill the alias.
const ALIAS_ALLOW_RESERVED: u32 = 0x200;
/// Alias flag: of the matching references, the closest one fills the alias.
const ALIAS_MATCHING_REF_CLOSEST: u32 = 0x2000;
/// Alias flag: only actors match.
const ALIAS_MATCHING_REF_ACTORS_ONLY: u32 = 0x40000;

#[derive(Debug, Clone, PartialEq)]
pub struct Quest {
    pub form_key: String,
    pub editor_id: Option<String>,
    pub name: Option<String>,
    pub priority: u8,
    pub quest_type: Option<String>,
    /// Raw DNAM flags.
    pub flags: u32,
    /// The four-character story event type, `None` when the quest has none.
    pub event: Option<String>,
    /// Globals the quest text tokens read, in record order.
    pub text_globals: Vec<String>,
    pub stages: BTreeMap<u16, QuestStage>,
    pub objectives: BTreeMap<u16, Objective>,
    /// By alias id; [`Alias::ord`] gives the record order.
    pub aliases: BTreeMap<u32, Alias>,
    /// The conditions of the quest's dialogue.
    pub dialogue_conditions: Vec<Condition>,
    pub event_conditions: Vec<Condition>,
}

impl Quest {
    pub fn start_game_enabled(&self) -> bool {
        self.flags & QUEST_START_GAME_ENABLED != 0
    }

    pub fn allow_repeated_stages(&self) -> bool {
        self.flags & QUEST_ALLOW_REPEATED_STAGES != 0
    }

    pub fn run_once(&self) -> bool {
        self.flags & QUEST_RUN_ONCE != 0
    }

    /// The aliases in record order, the order they fill in.
    pub fn aliases_in_record_order(&self) -> Vec<&Alias> {
        let mut aliases: Vec<&Alias> = self.aliases.values().collect();
        aliases.sort_by_key(|alias| alias.ord);
        aliases
    }

    /// The editor id where the quest has one, else its form key; for messages.
    pub fn label(&self) -> &str {
        self.editor_id.as_deref().unwrap_or(&self.form_key)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct QuestStage {
    pub index: u16,
    /// Raw stage flags.
    pub flags: u32,
    /// In record order; the first one whose conditions hold is the one a set stage shows.
    pub log_entries: Vec<LogEntry>,
}

impl QuestStage {
    pub fn is_startup(&self) -> bool {
        self.flags & STAGE_STARTUP != 0
    }

    pub fn is_shutdown(&self) -> bool {
        self.flags & STAGE_SHUTDOWN != 0
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct LogEntry {
    /// The database row id, which the entry's conditions point at.
    pub row_id: i64,
    /// 0-based position among the entries of the stage.
    pub index: u32,
    /// Raw log entry flags.
    pub flags: u32,
    pub text: Option<String>,
    pub next_quest: Option<String>,
    pub conditions: Vec<Condition>,
}

impl LogEntry {
    pub fn completes_quest(&self) -> bool {
        self.flags & LOG_ENTRY_COMPLETES_QUEST != 0
    }

    pub fn fails_quest(&self) -> bool {
        self.flags & LOG_ENTRY_FAILS_QUEST != 0
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Objective {
    pub index: u16,
    /// Raw objective flags.
    pub flags: u32,
    pub text: Option<String>,
    /// In record order.
    pub targets: Vec<ObjectiveTarget>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ObjectiveTarget {
    /// The database row id, which the target's conditions point at.
    pub row_id: i64,
    /// The id of the alias of the same quest the target points at.
    pub alias: u32,
    /// Raw target flags.
    pub flags: u32,
    pub keyword: Option<String>,
    pub conditions: Vec<Condition>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AliasKind {
    Reference,
    Location,
    /// A reference alias the data marks as a collection; it keeps the fill of a reference alias.
    Collection,
}

impl AliasKind {
    fn parse(value: &str, row: &str) -> anyhow::Result<Self> {
        Ok(match value {
            "reference" => Self::Reference,
            "location" => Self::Location,
            "collection" => Self::Collection,
            other => anyhow::bail!("{row}: unknown alias kind `{other}`"),
        })
    }

    fn allows(self, fill: &AliasFill) -> bool {
        let any_kind = matches!(
            fill,
            AliasFill::None
                | AliasFill::Conditions
                | AliasFill::External { .. }
                | AliasFill::FromEvent { .. }
        );
        let reference_shape = matches!(
            fill,
            AliasFill::Forced { .. }
                | AliasFill::UniqueActor { .. }
                | AliasFill::LocationAliasRef { .. }
                | AliasFill::NearAlias { .. }
                | AliasFill::Create { .. }
        );
        let location_shape = matches!(
            fill,
            AliasFill::SpecificLocation { .. } | AliasFill::AliasLocation { .. }
        );
        any_kind
            || match self {
                Self::Reference | Self::Collection => reference_shape,
                Self::Location => location_shape,
            }
    }
}

/// How the alias finds what it holds. The conditions of the alias narrow every shape.
#[derive(Debug, Clone, PartialEq)]
pub enum AliasFill {
    /// No shape and no conditions: data does not fill the alias.
    None,
    /// No shape, only fill conditions.
    Conditions,
    Forced {
        reference: String,
    },
    UniqueActor {
        actor: String,
    },
    /// A reference alias finds a reference of `ref_type` in a location alias.
    LocationAliasRef {
        location_alias: u32,
        keyword: Option<String>,
        ref_type: String,
    },
    SpecificLocation {
        location: String,
    },
    /// A location alias takes the location of a reference alias, narrowed by a keyword.
    AliasLocation {
        reference_alias: u32,
        keyword: Option<String>,
    },
    NearAlias {
        alias: u32,
        /// Raw ALNT, `None` when the record has none.
        near_type: Option<u32>,
    },
    FromEvent {
        event: Option<String>,
        data: Option<Vec<u8>>,
    },
    Create {
        object: String,
        alias: u32,
        /// Raw ALCA mode: 0 at, 0x8000 in.
        mode: u32,
        /// Raw ALCL.
        level: u32,
    },
    External {
        quest: String,
        alias: u32,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Alias {
    /// The database row id, which the alias's forms, linked aliases and conditions point at.
    pub row_id: i64,
    /// The id scripts and objective targets use.
    pub alias_id: u32,
    /// 0-based position among the aliases of the quest, in record order.
    pub ord: u32,
    pub kind: AliasKind,
    pub name: Option<String>,
    /// Raw FNAM flags.
    pub flags: Option<u32>,
    pub fill: AliasFill,
    /// The alias the match is closest to, whatever the fill shape.
    pub closest_to_alias: Option<u32>,
    /// The alias the filled reference is forced into.
    pub force_into_alias: Option<u32>,
    /// Message form key.
    pub display_name: Option<String>,
    /// What the display name message says: its title, else its body; `None` for an alias without
    /// a display name and for a message the database lacks or leaves blank.
    pub display_text: Option<String>,
    /// The marker count of a collection alias; `None` for the other kinds and for a collection without one.
    pub max_initial_fill: Option<u32>,
    pub forms: Vec<AliasForm>,
    pub linked_aliases: Vec<LinkedAlias>,
    /// The fill conditions.
    pub conditions: Vec<Condition>,
}

impl Alias {
    fn has_flag(&self, bit: u32) -> bool {
        self.flags.is_some_and(|flags| flags & bit != 0)
    }

    pub fn reserves(&self) -> bool {
        self.has_flag(ALIAS_RESERVES)
    }

    /// An optional alias that stays empty does not block the quest start.
    pub fn is_optional(&self) -> bool {
        self.has_flag(ALIAS_OPTIONAL)
    }

    pub fn matching_ref_in_loaded_area(&self) -> bool {
        self.has_flag(ALIAS_MATCHING_REF_IN_LOADED_AREA)
    }

    pub fn allow_disabled(&self) -> bool {
        self.has_flag(ALIAS_ALLOW_DISABLED)
    }

    pub fn allow_reserved(&self) -> bool {
        self.has_flag(ALIAS_ALLOW_RESERVED)
    }

    pub fn matching_ref_closest(&self) -> bool {
        self.has_flag(ALIAS_MATCHING_REF_CLOSEST)
    }

    pub fn allow_reuse_in_quest(&self) -> bool {
        self.has_flag(ALIAS_ALLOW_REUSE_IN_QUEST)
    }

    pub fn allow_dead(&self) -> bool {
        self.has_flag(ALIAS_ALLOW_DEAD)
    }

    pub fn matching_ref_actors_only(&self) -> bool {
        self.has_flag(ALIAS_MATCHING_REF_ACTORS_ONLY)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AliasFormKind {
    Package,
    Faction,
    Keyword,
    Item,
    Spell,
    VoiceType,
    ForcedVoice,
    DeathItem,
    SpectatorOverrideList,
    ObserveDeadBodyOverrideList,
    GuardWarnOverrideList,
    CombatOverrideList,
}

impl AliasFormKind {
    fn parse(value: &str, row: &str) -> anyhow::Result<Self> {
        Ok(match value {
            "package" => Self::Package,
            "faction" => Self::Faction,
            "keyword" => Self::Keyword,
            "item" => Self::Item,
            "spell" => Self::Spell,
            "voice_type" => Self::VoiceType,
            "forced_voice" => Self::ForcedVoice,
            "death_item" => Self::DeathItem,
            "spectator_override_list" => Self::SpectatorOverrideList,
            "observe_dead_body_override_list" => Self::ObserveDeadBodyOverrideList,
            "guard_warn_override_list" => Self::GuardWarnOverrideList,
            "combat_override_list" => Self::CombatOverrideList,
            other => anyhow::bail!("{row}: unknown alias form kind `{other}`"),
        })
    }
}

/// A form an alias hands to the reference it fills.
#[derive(Debug, Clone, PartialEq)]
pub struct AliasForm {
    pub kind: AliasFormKind,
    pub form: String,
    /// Set for items only.
    pub count: Option<u32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LinkedAlias {
    /// `None` for the link with no keyword.
    pub keyword: Option<String>,
    pub linked_alias: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocationRefList {
    Static,
    Unique,
    Persistent,
}

impl LocationRefList {
    fn parse(value: &str, row: &str) -> anyhow::Result<Self> {
        Ok(match value {
            "static" => Self::Static,
            "unique" => Self::Unique,
            "persistent" => Self::Persistent,
            other => anyhow::bail!("{row}: unknown location reference list `{other}`"),
        })
    }
}

/// One entry of a reference list of a location (LCTN). Which fields are set depends on the list:
/// static entries carry a marker reference, a ref type, the location and a grid cell; unique ones
/// an actor base, a reference and a location; persistent ones a reference, a location and a grid cell.
#[derive(Debug, Clone, PartialEq)]
pub struct LocationRefEntry {
    pub list: LocationRefList,
    /// 0-based position inside its subrecord list.
    pub ord: u32,
    /// Whether the entry comes from an actor-cell list; `None` for the reference-cell lists.
    pub is_actor: Option<bool>,
    pub reference: Option<String>,
    pub ref_type: Option<String>,
    pub at_location: Option<String>,
    pub grid: Option<(i32, i32)>,
    pub actor_base: Option<String>,
}

/// Form key of a form (scene, topic info, package) to the quest its record names, `None` when it
/// names none. A form absent from the map is not known as a form of that kind.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OwnerQuests(HashMap<String, Option<String>>);

impl OwnerQuests {
    /// `None` for a form the map does not know; `Some(None)` for a known form that names no quest.
    pub fn get(&self, form_key: &str) -> Option<Option<&str>> {
        self.0.get(form_key).map(Option::as_deref)
    }

    /// Every known form with its quest, in no particular order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, Option<&str>)> {
        self.0
            .iter()
            .map(|(form, quest)| (form.as_str(), quest.as_deref()))
    }
}

impl FromIterator<(String, Option<String>)> for OwnerQuests {
    fn from_iter<I: IntoIterator<Item = (String, Option<String>)>>(iter: I) -> Self {
        Self(iter.into_iter().collect())
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct QuestCatalog {
    /// By quest form key.
    pub quests: BTreeMap<String, Quest>,
    /// Placed reference form key to the location reference types (XLRT) it stands for, in record order.
    pub placed_ref_types: HashMap<String, Vec<String>>,
    /// Location form key to its reference list entries, in record order within each list.
    pub location_entries: HashMap<String, Vec<LocationRefEntry>>,
    /// Every scene with its parent quest; empty for a database without the scene quest column.
    pub scene_quests: OwnerQuests,
    /// Every topic info with the quest of its topic; empty for a database without the topic links.
    pub topic_info_quests: OwnerQuests,
    /// Every package with its owner quest; empty for a database without the package owner column.
    pub package_quests: OwnerQuests,
    /// The scenes of the quests and the dialogue of their lines; empty for a database without the
    /// scene tables.
    pub scenes: SceneCatalog,
}

impl QuestCatalog {
    /// Loads everything once; errors when a row is malformed or names a parent that does not exist.
    /// Callers check `DbSchema::quest_tables_present` first.
    pub(crate) fn from_connection(conn: &Connection, schema: DbSchema) -> anyhow::Result<Self> {
        let mut quests = load_quests(conn)?;
        load_text_globals(conn, &mut quests)?;
        load_stages(conn, &mut quests)?;
        load_log_entries(conn, &mut quests)?;
        load_objectives(conn, &mut quests)?;
        load_objective_targets(conn, &mut quests)?;
        load_aliases(conn, &mut quests)?;
        attach_quest_conditions(conn, &mut quests)?;
        Ok(Self {
            quests,
            placed_ref_types: load_placed_ref_types(conn)?,
            location_entries: load_location_entries(conn)?,
            scene_quests: load_owner_quests(
                conn,
                schema.scene_quest_column_present,
                "SELECT form_key, quest FROM scenes",
            )?,
            topic_info_quests: load_owner_quests(
                conn,
                schema.topic_info_quest_columns_present,
                "SELECT info.form_key, topic.quest FROM topic_infos info \
                 LEFT JOIN dialog_topics topic ON topic.form_key = info.topic",
            )?,
            package_quests: load_owner_quests(
                conn,
                schema.package_owner_quest_column_present,
                "SELECT form_key, owner_quest FROM packages",
            )?,
            scenes: SceneCatalog::from_connection(conn, schema)?,
        })
    }

    pub fn quest(&self, form_key: &str) -> Option<&Quest> {
        self.quests.get(form_key)
    }

    pub fn alias(&self, quest: &str, alias_id: u32) -> Option<&Alias> {
        self.quests.get(quest)?.aliases.get(&alias_id)
    }
}

type Quests = BTreeMap<String, Quest>;

fn quest_mut<'a>(quests: &'a mut Quests, key: &str, row: &str) -> anyhow::Result<&'a mut Quest> {
    quests
        .get_mut(key)
        .with_context(|| format!("{row} names unknown quest {key}"))
}

fn narrow_optional<T: TryFrom<i64>>(
    value: Option<i64>,
    column: &str,
    row: &str,
) -> anyhow::Result<Option<T>> {
    value.map(|value| narrow(value, column, row)).transpose()
}

fn load_quests(conn: &Connection) -> anyhow::Result<Quests> {
    let rows = collect_rows(
        conn,
        "SELECT form_key, editor_id, name, priority, quest_type, flags, event FROM quests ORDER BY form_key",
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, Option<String>>(6)?,
            ))
        },
    )?;
    let mut quests = Quests::new();
    for (form_key, editor_id, name, priority, quest_type, flags, event) in rows {
        let row = format!("quest {form_key}");
        let quest = Quest {
            priority: narrow(priority, "priority", &row)?,
            flags: narrow(flags, "flags", &row)?,
            form_key: form_key.clone(),
            editor_id,
            name,
            quest_type,
            event,
            text_globals: Vec::new(),
            stages: BTreeMap::new(),
            objectives: BTreeMap::new(),
            aliases: BTreeMap::new(),
            dialogue_conditions: Vec::new(),
            event_conditions: Vec::new(),
        };
        quests.insert(form_key, quest);
    }
    Ok(quests)
}

fn load_text_globals(conn: &Connection, quests: &mut Quests) -> anyhow::Result<()> {
    let rows = collect_rows(
        conn,
        "SELECT quest, global FROM quest_text_globals ORDER BY quest, ord",
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
    )?;
    for (quest, global) in rows {
        quest_mut(quests, &quest, "a quest text global")?
            .text_globals
            .push(global);
    }
    Ok(())
}

fn load_stages(conn: &Connection, quests: &mut Quests) -> anyhow::Result<()> {
    let rows = collect_rows(
        conn,
        "SELECT quest, stage, flags FROM quest_stages ORDER BY quest, stage",
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
            ))
        },
    )?;
    for (quest, stage, flags) in rows {
        let row = format!("quest {quest} stage {stage}");
        let index: u16 = narrow(stage, "stage", &row)?;
        let stage = QuestStage {
            index,
            flags: narrow(flags, "flags", &row)?,
            log_entries: Vec::new(),
        };
        quest_mut(quests, &quest, &row)?.stages.insert(index, stage);
    }
    Ok(())
}

fn load_log_entries(conn: &Connection, quests: &mut Quests) -> anyhow::Result<()> {
    let mut conditions = load_conditions::<i64>(
        conn,
        "quest_log_entry_conditions",
        "entry",
        "quest log entry",
    )?;
    let rows = collect_rows(
        conn,
        "SELECT id, quest, stage, entry_index, flags, text, next_quest FROM quest_log_entries \
         ORDER BY quest, stage, entry_index",
        |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, Option<String>>(6)?,
            ))
        },
    )?;
    for (id, quest, stage, index, flags, text, next_quest) in rows {
        let row = format!("quest {quest} stage {stage} log entry {index}");
        let stage: u16 = narrow(stage, "stage", &row)?;
        let entry = LogEntry {
            row_id: id,
            index: narrow(index, "entry_index", &row)?,
            flags: narrow(flags, "flags", &row)?,
            text,
            next_quest,
            conditions: conditions.remove(&id).unwrap_or_default(),
        };
        quest_mut(quests, &quest, &row)?
            .stages
            .get_mut(&stage)
            .with_context(|| format!("{row} belongs to a stage the quest does not have"))?
            .log_entries
            .push(entry);
    }
    reject_unclaimed(&conditions, "quest log entry conditions", "log entry")
}

fn load_objectives(conn: &Connection, quests: &mut Quests) -> anyhow::Result<()> {
    let rows = collect_rows(
        conn,
        "SELECT quest, objective, flags, text FROM quest_objectives ORDER BY quest, objective",
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        },
    )?;
    for (quest, objective, flags, text) in rows {
        let row = format!("quest {quest} objective {objective}");
        let index: u16 = narrow(objective, "objective", &row)?;
        let objective = Objective {
            index,
            flags: narrow(flags, "flags", &row)?,
            text,
            targets: Vec::new(),
        };
        quest_mut(quests, &quest, &row)?
            .objectives
            .insert(index, objective);
    }
    Ok(())
}

fn load_objective_targets(conn: &Connection, quests: &mut Quests) -> anyhow::Result<()> {
    let mut conditions = load_conditions::<i64>(
        conn,
        "quest_objective_target_conditions",
        "target",
        "quest objective target",
    )?;
    let rows = collect_rows(
        conn,
        "SELECT id, quest, objective, ord, alias, flags, keyword FROM quest_objective_targets \
         ORDER BY quest, objective, ord",
        |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, Option<String>>(6)?,
            ))
        },
    )?;
    for (id, quest, objective, ord, alias, flags, keyword) in rows {
        let row = format!("quest {quest} objective {objective} target {ord}");
        let objective: u16 = narrow(objective, "objective", &row)?;
        let target = ObjectiveTarget {
            row_id: id,
            alias: narrow(alias, "alias", &row)?,
            flags: narrow(flags, "flags", &row)?,
            keyword,
            conditions: conditions.remove(&id).unwrap_or_default(),
        };
        quest_mut(quests, &quest, &row)?
            .objectives
            .get_mut(&objective)
            .with_context(|| format!("{row} belongs to an objective the quest does not have"))?
            .targets
            .push(target);
    }
    reject_unclaimed(
        &conditions,
        "quest objective target conditions",
        "objective target",
    )
}

struct AliasRow {
    id: i64,
    quest: String,
    alias_id: i64,
    ord: i64,
    kind: String,
    name: Option<String>,
    flags: Option<i64>,
    fill_type: String,
    forced_ref: Option<String>,
    unique_actor: Option<String>,
    specific_location: Option<String>,
    location_alias: Option<i64>,
    location_keyword: Option<String>,
    ref_type: Option<String>,
    near_alias: Option<i64>,
    near_type: Option<i64>,
    event: Option<String>,
    event_data: Option<Vec<u8>>,
    external_quest: Option<String>,
    external_alias: Option<i64>,
    create_object: Option<String>,
    create_alias: Option<i64>,
    create_mode: Option<i64>,
    create_level: Option<i64>,
    closest_to_alias: Option<i64>,
    force_into_alias: Option<i64>,
    display_name: Option<String>,
    max_initial_fill: Option<i64>,
}

fn read_alias_rows(conn: &Connection) -> anyhow::Result<Vec<AliasRow>> {
    collect_rows(
        conn,
        "SELECT id, quest, alias_id, ord, kind, name, flags, fill_type, forced_ref, unique_actor, \
         specific_location, location_alias, location_keyword, ref_type, near_alias, near_type, event, \
         event_data, external_quest, external_alias, create_object, create_alias, create_mode, \
         create_level, closest_to_alias, force_into_alias, display_name, max_initial_fill \
         FROM quest_aliases ORDER BY quest, ord",
        |row| {
            Ok(AliasRow {
                id: row.get(0)?,
                quest: row.get(1)?,
                alias_id: row.get(2)?,
                ord: row.get(3)?,
                kind: row.get(4)?,
                name: row.get(5)?,
                flags: row.get(6)?,
                fill_type: row.get(7)?,
                forced_ref: row.get(8)?,
                unique_actor: row.get(9)?,
                specific_location: row.get(10)?,
                location_alias: row.get(11)?,
                location_keyword: row.get(12)?,
                ref_type: row.get(13)?,
                near_alias: row.get(14)?,
                near_type: row.get(15)?,
                event: row.get(16)?,
                event_data: row.get(17)?,
                external_quest: row.get(18)?,
                external_alias: row.get(19)?,
                create_object: row.get(20)?,
                create_alias: row.get(21)?,
                create_mode: row.get(22)?,
                create_level: row.get(23)?,
                closest_to_alias: row.get(24)?,
                force_into_alias: row.get(25)?,
                display_name: row.get(26)?,
                max_initial_fill: row.get(27)?,
            })
        },
    )
}

fn alias_fill(row: &mut AliasRow, label: &str) -> anyhow::Result<AliasFill> {
    let alias_column = |value: Option<i64>, column: &str| -> anyhow::Result<u32> {
        narrow(required(value, column, label)?, column, label)
    };
    Ok(match row.fill_type.as_str() {
        "none" => AliasFill::None,
        "conditions" => AliasFill::Conditions,
        "forced" => AliasFill::Forced {
            reference: required(row.forced_ref.take(), "forced_ref", label)?,
        },
        "unique_actor" => AliasFill::UniqueActor {
            actor: required(row.unique_actor.take(), "unique_actor", label)?,
        },
        "location_alias_ref" => AliasFill::LocationAliasRef {
            location_alias: alias_column(row.location_alias, "location_alias")?,
            keyword: row.location_keyword.take(),
            ref_type: required(row.ref_type.take(), "ref_type", label)?,
        },
        "specific_location" => AliasFill::SpecificLocation {
            location: required(row.specific_location.take(), "specific_location", label)?,
        },
        "alias_location" => AliasFill::AliasLocation {
            reference_alias: alias_column(row.location_alias, "location_alias")?,
            keyword: row.location_keyword.take(),
        },
        "near_alias" => AliasFill::NearAlias {
            alias: alias_column(row.near_alias, "near_alias")?,
            near_type: narrow_optional(row.near_type, "near_type", label)?,
        },
        "from_event" => AliasFill::FromEvent {
            event: row.event.take(),
            data: row.event_data.take(),
        },
        "create" => AliasFill::Create {
            object: required(row.create_object.take(), "create_object", label)?,
            alias: alias_column(row.create_alias, "create_alias")?,
            mode: alias_column(row.create_mode, "create_mode")?,
            level: alias_column(row.create_level, "create_level")?,
        },
        "external" => AliasFill::External {
            quest: required(row.external_quest.take(), "external_quest", label)?,
            alias: alias_column(row.external_alias, "external_alias")?,
        },
        other => anyhow::bail!("{label}: unknown fill type `{other}`"),
    })
}

fn load_aliases(conn: &Connection, quests: &mut Quests) -> anyhow::Result<()> {
    let mut forms = load_alias_forms(conn)?;
    let mut linked = load_linked_aliases(conn)?;
    let mut conditions =
        load_conditions::<i64>(conn, "quest_alias_conditions", "alias_row", "quest alias")?;
    let message_texts = load_display_messages(conn)?;
    for mut row in read_alias_rows(conn)? {
        let label = format!("quest {} alias row {}", row.quest, row.id);
        let kind = AliasKind::parse(&row.kind, &label)?;
        let fill = alias_fill(&mut row, &label)?;
        anyhow::ensure!(
            kind.allows(&fill),
            "{label}: a {kind:?} alias cannot have the fill {fill:?}"
        );
        let alias_id: u32 = narrow(row.alias_id, "alias_id", &label)?;
        let alias = Alias {
            row_id: row.id,
            alias_id,
            ord: narrow(row.ord, "ord", &label)?,
            kind,
            name: row.name,
            flags: narrow_optional(row.flags, "flags", &label)?,
            fill,
            closest_to_alias: narrow_optional(row.closest_to_alias, "closest_to_alias", &label)?,
            force_into_alias: narrow_optional(row.force_into_alias, "force_into_alias", &label)?,
            display_text: row
                .display_name
                .as_ref()
                .and_then(|message| message_texts.get(message))
                .cloned(),
            display_name: row.display_name,
            max_initial_fill: narrow_optional(row.max_initial_fill, "max_initial_fill", &label)?,
            forms: forms.remove(&row.id).unwrap_or_default(),
            linked_aliases: linked.remove(&row.id).unwrap_or_default(),
            conditions: conditions.remove(&row.id).unwrap_or_default(),
        };
        quest_mut(quests, &row.quest, &label)?
            .aliases
            .insert(alias_id, alias);
    }
    reject_unclaimed(&forms, "quest alias forms", "alias")?;
    reject_unclaimed(&linked, "quest alias linked aliases", "alias")?;
    reject_unclaimed(&conditions, "quest alias conditions", "alias")
}

/// The text of every message an alias names as its display name, by message form key. The title
/// is the name the message record gives; the body is only used where a message has no title.
fn load_display_messages(conn: &Connection) -> anyhow::Result<HashMap<String, String>> {
    let rows = collect_rows(
        conn,
        "SELECT form_key, title, body FROM messages \
         WHERE form_key IN (SELECT display_name FROM quest_aliases WHERE display_name IS NOT NULL)",
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        },
    )?;
    let present = |text: Option<String>| text.filter(|text| !text.trim().is_empty());
    Ok(rows
        .into_iter()
        .filter_map(|(form_key, title, body)| Some((form_key, present(title).or(present(body))?)))
        .collect())
}

fn load_alias_forms(conn: &Connection) -> anyhow::Result<HashMap<i64, Vec<AliasForm>>> {
    let rows = collect_rows(
        conn,
        "SELECT alias_row, kind, form, count FROM quest_alias_forms ORDER BY alias_row, kind, ord",
        |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<i64>>(3)?,
            ))
        },
    )?;
    let mut grouped: HashMap<i64, Vec<AliasForm>> = HashMap::new();
    for (alias_row, kind, form, count) in rows {
        let row = format!("alias row {alias_row} form {form}");
        grouped.entry(alias_row).or_default().push(AliasForm {
            kind: AliasFormKind::parse(&kind, &row)?,
            count: narrow_optional(count, "count", &row)?,
            form,
        });
    }
    Ok(grouped)
}

fn load_linked_aliases(conn: &Connection) -> anyhow::Result<HashMap<i64, Vec<LinkedAlias>>> {
    let rows = collect_rows(
        conn,
        "SELECT alias_row, keyword, linked_alias FROM quest_alias_linked_aliases ORDER BY alias_row, ord",
        |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, i64>(2)?,
            ))
        },
    )?;
    let mut grouped: HashMap<i64, Vec<LinkedAlias>> = HashMap::new();
    for (alias_row, keyword, linked_alias) in rows {
        let row = format!("alias row {alias_row} linked alias");
        grouped.entry(alias_row).or_default().push(LinkedAlias {
            keyword,
            linked_alias: narrow(linked_alias, "linked_alias", &row)?,
        });
    }
    Ok(grouped)
}

fn attach_quest_conditions(conn: &Connection, quests: &mut Quests) -> anyhow::Result<()> {
    let mut dialogue =
        load_conditions::<String>(conn, "quest_dialogue_conditions", "quest", "quest dialogue")?;
    let mut events =
        load_conditions::<String>(conn, "quest_event_conditions", "quest", "quest event")?;
    for (key, quest) in quests.iter_mut() {
        quest.dialogue_conditions = dialogue.remove(key).unwrap_or_default();
        quest.event_conditions = events.remove(key).unwrap_or_default();
    }
    reject_unclaimed(&dialogue, "quest dialogue conditions", "quest")?;
    reject_unclaimed(&events, "quest event conditions", "quest")
}

/// Fails on condition or child rows whose owner was not loaded, which a dangling owner column causes.
fn reject_unclaimed<K: std::fmt::Display + Ord, V>(
    leftover: &HashMap<K, V>,
    table: &str,
    owner: &str,
) -> anyhow::Result<()> {
    match leftover.keys().min() {
        None => Ok(()),
        Some(first) => anyhow::bail!("{table} name {owner} {first}, which does not exist"),
    }
}

fn load_placed_ref_types(conn: &Connection) -> anyhow::Result<HashMap<String, Vec<String>>> {
    let rows = collect_rows(
        conn,
        "SELECT ref, ref_type FROM placed_location_ref_types ORDER BY ref, ord",
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
    )?;
    let mut grouped: HashMap<String, Vec<String>> = HashMap::new();
    for (reference, ref_type) in rows {
        grouped.entry(reference).or_default().push(ref_type);
    }
    Ok(grouped)
}

/// The form to quest rows of `query`, or none when the schema lacks the columns it reads.
fn load_owner_quests(conn: &Connection, present: bool, query: &str) -> anyhow::Result<OwnerQuests> {
    if !present {
        return Ok(OwnerQuests::default());
    }
    Ok(collect_rows(conn, query, |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
    })?
    .into_iter()
    .collect())
}

fn load_location_entries(
    conn: &Connection,
) -> anyhow::Result<HashMap<String, Vec<LocationRefEntry>>> {
    let rows = collect_rows(
        conn,
        "SELECT location, list, ord, is_actor, ref, ref_type, at_location, grid_x, grid_y, actor_base \
         FROM location_ref_entries ORDER BY location, list, ord, id",
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, Option<i64>>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, Option<i64>>(7)?,
                row.get::<_, Option<i64>>(8)?,
                row.get::<_, Option<String>>(9)?,
            ))
        },
    )?;
    let mut grouped: HashMap<String, Vec<LocationRefEntry>> = HashMap::new();
    for (location, list, ord, is_actor, reference, ref_type, at_location, grid_x, grid_y, base) in
        rows
    {
        let row = format!("location {location} {list} entry {ord}");
        let grid = match (grid_x, grid_y) {
            (Some(x), Some(y)) => Some((narrow(x, "grid_x", &row)?, narrow(y, "grid_y", &row)?)),
            (None, None) => None,
            _ => anyhow::bail!("{row}: only one of grid_x and grid_y is set"),
        };
        let is_actor = is_actor
            .map(|value| flag(value, "is_actor", &row))
            .transpose()?;
        let entry = LocationRefEntry {
            list: LocationRefList::parse(&list, &row)?,
            ord: narrow(ord, "ord", &row)?,
            is_actor,
            reference,
            ref_type,
            at_location,
            grid,
            actor_base: base,
        };
        grouped.entry(location).or_default().push(entry);
    }
    Ok(grouped)
}

#[cfg(test)]
mod tests {
    use std::fmt::Write;

    use super::*;
    use crate::assets::db::test_support::database_with;

    fn catalog(statements: &str) -> anyhow::Result<QuestCatalog> {
        let db = database_with(statements);
        db.get_quest_catalog()
            .map(|catalog| catalog.expect("the real schema carries the quest tables"))
    }

    fn catalog_error(statements: &str) -> String {
        format!("{:#}", catalog(statements).unwrap_err())
    }

    const QUEST: &str = "INSERT INTO quests (form_key, editor_id, name, priority, quest_type, flags, event) \
                         VALUES ('Q1', 'TestQuest', 'A Test Quest', 50, 'MainQuest', 0x109, 'ABCD');";

    fn with_quest(statements: &str) -> String {
        format!("{QUEST} {statements}")
    }

    fn alias_insert(
        id: i64,
        alias_id: i64,
        ord: i64,
        kind: &str,
        fill_type: &str,
        set: &str,
    ) -> String {
        format!(
            "INSERT INTO quest_aliases (id, quest, alias_id, ord, kind, flags, fill_type) \
             VALUES ({id}, 'Q1', {alias_id}, {ord}, '{kind}', {flags}, '{fill_type}'); \
             {set}",
            flags = 0,
        )
    }

    fn condition_columns() -> &'static str {
        "ord, function, compare_op, or_flag, flags, compare_value, run_on"
    }

    #[test]
    fn a_quest_is_read_with_its_raw_flags_and_the_named_bits() {
        let catalog = catalog(&with_quest("")).unwrap();

        let quest = catalog.quest("Q1").unwrap();
        assert_eq!(quest.editor_id.as_deref(), Some("TestQuest"));
        assert_eq!(quest.name.as_deref(), Some("A Test Quest"));
        assert_eq!(quest.priority, 50);
        assert_eq!(quest.quest_type.as_deref(), Some("MainQuest"));
        assert_eq!(quest.event.as_deref(), Some("ABCD"));
        assert_eq!(quest.flags, 0x109);
        assert!(quest.start_game_enabled());
        assert!(quest.allow_repeated_stages());
        assert!(quest.run_once());
        assert_eq!(quest.label(), "TestQuest");
    }

    #[test]
    fn a_quest_without_the_named_bits_reports_none_of_them() {
        let catalog = catalog(
            "INSERT INTO quests (form_key, priority, flags) VALUES ('Q2', 0, 0x2 | 0x10 | 0x800);",
        )
        .unwrap();

        let quest = catalog.quest("Q2").unwrap();
        assert!(!quest.start_game_enabled() && !quest.allow_repeated_stages() && !quest.run_once());
        assert_eq!(quest.label(), "Q2");
    }

    #[test]
    fn text_globals_stages_and_log_entries_come_in_record_order_with_their_conditions() {
        let catalog = catalog(&with_quest(&format!(
            "INSERT INTO quest_text_globals (quest, ord, global) VALUES ('Q1', 1, 'G2'), ('Q1', 0, 'G1');
             INSERT INTO quest_stages (quest, stage, flags) VALUES ('Q1', 20, 0x4), ('Q1', 10, 0x2), ('Q1', 15, 0);
             INSERT INTO quest_log_entries (id, quest, stage, entry_index, flags, text, next_quest) VALUES
                 (100, 'Q1', 10, 1, 2, 'second', 'Q2'),
                 (101, 'Q1', 10, 0, 1, 'first', NULL),
                 (102, 'Q1', 20, 0, 0, NULL, NULL);
             INSERT INTO quest_log_entry_conditions (entry, {columns}) VALUES
                 (101, 1, 72, 0, 1, 0, 1.0, 0), (101, 0, 56, 3, 0, 2, 5.0, 0);",
            columns = condition_columns()
        )))
        .unwrap();

        let quest = catalog.quest("Q1").unwrap();
        assert_eq!(quest.text_globals, ["G1", "G2"]);
        assert_eq!(
            quest.stages.keys().copied().collect::<Vec<_>>(),
            [10, 15, 20]
        );
        assert!(quest.stages[&10].is_startup() && !quest.stages[&10].is_shutdown());
        assert!(quest.stages[&20].is_shutdown() && !quest.stages[&20].is_startup());
        let entries = &quest.stages[&10].log_entries;
        assert_eq!(
            entries
                .iter()
                .map(|e| (e.row_id, e.index))
                .collect::<Vec<_>>(),
            [(101, 0), (100, 1)]
        );
        assert!(entries[0].completes_quest() && !entries[0].fails_quest());
        assert!(entries[1].fails_quest() && !entries[1].completes_quest());
        assert_eq!(entries[0].text.as_deref(), Some("first"));
        assert_eq!(entries[1].next_quest.as_deref(), Some("Q2"));
        assert_eq!(
            entries[0]
                .conditions
                .iter()
                .map(|c| c.function)
                .collect::<Vec<_>>(),
            [56, 72]
        );
        assert_eq!(entries[1].conditions, Vec::new());
        assert_eq!(quest.stages[&15].log_entries, Vec::new());
    }

    #[test]
    fn objectives_carry_their_targets_and_target_conditions() {
        let catalog = catalog(&with_quest(&format!(
            "INSERT INTO quest_objectives (quest, objective, flags, text) VALUES ('Q1', 20, 1, 'later'), ('Q1', 10, 0, NULL);
             INSERT INTO quest_objective_targets (id, quest, objective, ord, alias, flags, keyword) VALUES
                 (7, 'Q1', 10, 1, 4, 2, NULL), (8, 'Q1', 10, 0, 3, 5, 'KW');
             INSERT INTO quest_objective_target_conditions (target, {columns}) VALUES (8, 0, 56, 0, 0, 0, 1.0, 0);",
            columns = condition_columns()
        )))
        .unwrap();

        let objectives = &catalog.quest("Q1").unwrap().objectives;
        assert_eq!(objectives.keys().copied().collect::<Vec<_>>(), [10, 20]);
        assert_eq!(objectives[&20].text.as_deref(), Some("later"));
        assert_eq!(objectives[&20].flags, 1);
        let targets = &objectives[&10].targets;
        assert_eq!(
            targets
                .iter()
                .map(|t| (t.row_id, t.alias, t.flags))
                .collect::<Vec<_>>(),
            [(8, 3, 5), (7, 4, 2)]
        );
        assert_eq!(targets[0].keyword.as_deref(), Some("KW"));
        assert_eq!(targets[0].conditions.len(), 1);
        assert_eq!(targets[1].conditions, Vec::new());
    }

    #[test]
    fn every_fill_type_is_read_with_its_data() {
        let aliases = [
            alias_insert(1, 10, 0, "reference", "none", ""),
            alias_insert(
                2,
                11,
                1,
                "reference",
                "forced",
                "UPDATE quest_aliases SET forced_ref = 'REF' WHERE id = 2;",
            ),
            alias_insert(
                3,
                12,
                2,
                "reference",
                "unique_actor",
                "UPDATE quest_aliases SET unique_actor = 'NPC' WHERE id = 3;",
            ),
            alias_insert(
                4,
                13,
                3,
                "reference",
                "location_alias_ref",
                "UPDATE quest_aliases SET location_alias = 20, location_keyword = 'KW', ref_type = 'RT' WHERE id = 4;",
            ),
            alias_insert(
                5,
                14,
                4,
                "reference",
                "near_alias",
                "UPDATE quest_aliases SET near_alias = 11, near_type = 3 WHERE id = 5;",
            ),
            alias_insert(
                6,
                15,
                5,
                "reference",
                "from_event",
                "UPDATE quest_aliases SET event = 'EVNT', event_data = x'0102' WHERE id = 6;",
            ),
            alias_insert(
                7,
                16,
                6,
                "reference",
                "create",
                "UPDATE quest_aliases SET create_object = 'OBJ', create_alias = 20, create_mode = 32768, create_level = 2 WHERE id = 7;",
            ),
            alias_insert(
                8,
                17,
                7,
                "reference",
                "external",
                "UPDATE quest_aliases SET external_quest = 'Q9', external_alias = 5 WHERE id = 8;",
            ),
            alias_insert(9, 18, 8, "reference", "conditions", ""),
            alias_insert(
                10,
                20,
                9,
                "location",
                "specific_location",
                "UPDATE quest_aliases SET specific_location = 'LOC' WHERE id = 10;",
            ),
            alias_insert(
                11,
                21,
                10,
                "location",
                "alias_location",
                "UPDATE quest_aliases SET location_alias = 11 WHERE id = 11;",
            ),
            alias_insert(
                12,
                22,
                11,
                "collection",
                "unique_actor",
                "UPDATE quest_aliases SET unique_actor = 'NPC2', max_initial_fill = 4 WHERE id = 12;",
            ),
        ]
        .concat();

        let catalog = catalog(&with_quest(&aliases)).unwrap();

        let fill = |alias_id| catalog.alias("Q1", alias_id).unwrap().fill.clone();
        assert_eq!(fill(10), AliasFill::None);
        assert_eq!(
            fill(11),
            AliasFill::Forced {
                reference: "REF".into()
            }
        );
        assert_eq!(
            fill(12),
            AliasFill::UniqueActor {
                actor: "NPC".into()
            }
        );
        assert_eq!(
            fill(13),
            AliasFill::LocationAliasRef {
                location_alias: 20,
                keyword: Some("KW".into()),
                ref_type: "RT".into()
            }
        );
        assert_eq!(
            fill(14),
            AliasFill::NearAlias {
                alias: 11,
                near_type: Some(3)
            }
        );
        assert_eq!(
            fill(15),
            AliasFill::FromEvent {
                event: Some("EVNT".into()),
                data: Some(vec![1, 2])
            }
        );
        assert_eq!(
            fill(16),
            AliasFill::Create {
                object: "OBJ".into(),
                alias: 20,
                mode: 0x8000,
                level: 2
            }
        );
        assert_eq!(
            fill(17),
            AliasFill::External {
                quest: "Q9".into(),
                alias: 5
            }
        );
        assert_eq!(fill(18), AliasFill::Conditions);
        assert_eq!(
            fill(20),
            AliasFill::SpecificLocation {
                location: "LOC".into()
            }
        );
        assert_eq!(
            fill(21),
            AliasFill::AliasLocation {
                reference_alias: 11,
                keyword: None
            }
        );
        let collection = catalog.alias("Q1", 22).unwrap();
        assert_eq!(
            collection.fill,
            AliasFill::UniqueActor {
                actor: "NPC2".into()
            }
        );
        assert_eq!(
            (
                collection.kind,
                collection.flags,
                collection.max_initial_fill
            ),
            (AliasKind::Collection, Some(0), Some(4))
        );
        assert_eq!(catalog.alias("Q1", 10).unwrap().max_initial_fill, None);
    }

    #[test]
    fn an_alias_display_name_message_gives_its_title_else_its_body() {
        let aliases = [
            ("MSG_TITLE", 1),
            ("MSG_BODY", 2),
            ("MSG_BLANK", 3),
            ("MSG_MISSING", 4),
        ]
        .map(|(message, id)| {
            format!(
                "INSERT INTO quest_aliases (id, quest, alias_id, ord, kind, fill_type, display_name) \
                 VALUES ({id}, 'Q1', {id}, {id}, 'reference', 'none', '{message}');"
            )
        })
        .concat();
        let catalog = catalog(&with_quest(&format!(
            "{aliases}
             INSERT INTO messages (form_key, title, body) VALUES
                 ('MSG_TITLE', 'Gristle', 'Other'), ('MSG_BODY', NULL, 'Body text'),
                 ('MSG_BLANK', '  ', NULL);"
        )))
        .unwrap();

        let text = |alias_id| {
            catalog
                .alias("Q1", alias_id)
                .unwrap()
                .display_text
                .as_deref()
        };
        assert_eq!(text(1), Some("Gristle"));
        assert_eq!(text(2), Some("Body text"));
        assert_eq!(text(3), None);
        assert_eq!(text(4), None);
    }

    #[test]
    fn an_alias_carries_its_flags_forms_linked_aliases_and_conditions() {
        let alias = "INSERT INTO quest_aliases (id, quest, alias_id, ord, kind, name, flags, fill_type, closest_to_alias, force_into_alias, display_name) \
                     VALUES (1, 'Q1', 5, 3, 'reference', 'Hero', 0x1 | 0x2 | 0x20 | 0x80 | 0x200 | 0x2000, 'conditions', 6, 7, 'MSG');";
        let catalog = catalog(&with_quest(&format!(
            "{alias}
             INSERT INTO quest_alias_forms (alias_row, kind, ord, form, count) VALUES
                 (1, 'item', 1, 'ITEM2', 3), (1, 'item', 0, 'ITEM1', 1), (1, 'faction', 0, 'FACT', NULL);
             INSERT INTO quest_alias_linked_aliases (alias_row, ord, keyword, linked_alias) VALUES
                 (1, 1, 'KW', 9), (1, 0, NULL, 8);
             INSERT INTO quest_alias_conditions (alias_row, {columns}) VALUES (1, 0, 56, 0, 0, 0, 1.0, 0);",
            columns = condition_columns()
        )))
        .unwrap();

        let alias = catalog.alias("Q1", 5).unwrap();
        assert_eq!((alias.ord, alias.name.as_deref()), (3, Some("Hero")));
        assert_eq!(alias.flags, Some(0x2 | 0x1 | 0x20 | 0x80 | 0x200 | 0x2000));
        assert!(
            alias.reserves()
                && alias.is_optional()
                && alias.matching_ref_in_loaded_area()
                && alias.allow_disabled()
                && alias.allow_reserved()
                && alias.matching_ref_closest()
        );
        assert_eq!(
            (
                alias.closest_to_alias,
                alias.force_into_alias,
                alias.display_name.as_deref()
            ),
            (Some(6), Some(7), Some("MSG"))
        );
        let forms: Vec<(AliasFormKind, &str, Option<u32>)> = alias
            .forms
            .iter()
            .map(|form| (form.kind, form.form.as_str(), form.count))
            .collect();
        assert_eq!(
            forms,
            [
                (AliasFormKind::Faction, "FACT", None),
                (AliasFormKind::Item, "ITEM1", Some(1)),
                (AliasFormKind::Item, "ITEM2", Some(3)),
            ]
        );
        assert_eq!(
            alias.linked_aliases,
            [
                LinkedAlias {
                    keyword: None,
                    linked_alias: 8
                },
                LinkedAlias {
                    keyword: Some("KW".into()),
                    linked_alias: 9
                },
            ]
        );
        assert_eq!(alias.conditions.len(), 1);
    }

    #[test]
    fn an_alias_with_no_flag_bits_set_has_none_of_the_named_bits() {
        let catalog = catalog(&with_quest(&alias_insert(
            1,
            5,
            0,
            "collection",
            "none",
            "",
        )))
        .unwrap();

        let alias = catalog.alias("Q1", 5).unwrap();
        assert!(!alias.reserves() && !alias.is_optional() && !alias.allow_disabled());
    }

    #[test]
    fn aliases_are_listed_in_record_order_whatever_their_ids() {
        let aliases = [
            alias_insert(1, 30, 0, "reference", "none", ""),
            alias_insert(2, 5, 2, "reference", "none", ""),
            alias_insert(3, 12, 1, "reference", "none", ""),
        ]
        .concat();
        let catalog = catalog(&with_quest(&aliases)).unwrap();

        let ids: Vec<u32> = catalog
            .quest("Q1")
            .unwrap()
            .aliases_in_record_order()
            .iter()
            .map(|alias| alias.alias_id)
            .collect();

        assert_eq!(ids, [30, 12, 5]);
    }

    #[test]
    fn quest_level_condition_lists_are_kept_apart() {
        let catalog = catalog(&with_quest(&format!(
            "INSERT INTO quest_dialogue_conditions (quest, {columns}) VALUES ('Q1', 0, 11, 0, 0, 0, 1.0, 0), ('Q1', 1, 12, 0, 0, 0, 1.0, 0);
             INSERT INTO quest_event_conditions (quest, {columns}) VALUES ('Q1', 0, 13, 0, 0, 0, 1.0, 0);",
            columns = condition_columns()
        )))
        .unwrap();

        let quest = catalog.quest("Q1").unwrap();
        assert_eq!(
            quest
                .dialogue_conditions
                .iter()
                .map(|c| c.function)
                .collect::<Vec<_>>(),
            [11, 12]
        );
        assert_eq!(
            quest
                .event_conditions
                .iter()
                .map(|c| c.function)
                .collect::<Vec<_>>(),
            [13]
        );
    }

    #[test]
    fn placed_reference_types_and_location_entries_are_grouped_in_record_order() {
        let catalog = catalog(
            "INSERT INTO placed_location_ref_types (ref, ord, ref_type) VALUES ('R1', 1, 'T2'), ('R1', 0, 'T1'), ('R2', 0, 'T3');
             INSERT INTO location_ref_entries (id, location, list, ord, is_actor, ref, ref_type, at_location, grid_x, grid_y, actor_base) VALUES
                 (1, 'L1', 'static', 1, 1, 'MARKER2', 'T1', 'L1', -2, 3, NULL),
                 (2, 'L1', 'static', 0, 0, 'MARKER1', 'T2', NULL, 0, 0, NULL),
                 (3, 'L1', 'unique', 0, NULL, 'REF', NULL, 'L1', NULL, NULL, 'NPC'),
                 (4, 'L2', 'persistent', 0, 1, 'REF2', NULL, NULL, NULL, NULL, NULL);",
        )
        .unwrap();

        assert_eq!(catalog.placed_ref_types["R1"], ["T1", "T2"]);
        assert_eq!(catalog.placed_ref_types["R2"], ["T3"]);
        let entries = &catalog.location_entries["L1"];
        assert_eq!(entries.len(), 3);
        assert_eq!(
            (
                entries[0].list,
                entries[0].ord,
                entries[0].reference.as_deref()
            ),
            (LocationRefList::Static, 0, Some("MARKER1"))
        );
        assert_eq!(
            (entries[0].is_actor, entries[0].grid),
            (Some(false), Some((0, 0)))
        );
        assert_eq!(
            (entries[1].is_actor, entries[1].grid),
            (Some(true), Some((-2, 3)))
        );
        assert_eq!(entries[1].ref_type.as_deref(), Some("T1"));
        assert_eq!(entries[2].list, LocationRefList::Unique);
        assert_eq!(
            (
                entries[2].is_actor,
                entries[2].grid,
                entries[2].actor_base.as_deref()
            ),
            (None, None, Some("NPC"))
        );
        assert_eq!(
            catalog.location_entries["L2"][0].list,
            LocationRefList::Persistent
        );
    }

    #[test]
    fn every_scene_is_known_with_its_parent_quest_or_none() {
        let catalog =
            catalog("INSERT INTO scenes (form_key, quest) VALUES ('S1', 'Q1'), ('S2', NULL);")
                .unwrap();

        assert_eq!(catalog.scene_quests.get("S1"), Some(Some("Q1")));
        assert_eq!(catalog.scene_quests.get("S2"), Some(None));
        assert_eq!(catalog.scene_quests.get("S3"), None);
    }

    #[test]
    fn a_database_without_the_scene_quest_column_knows_no_scene() {
        let db = database_with(
            "INSERT INTO scenes (form_key, quest) VALUES ('S1', 'Q1'); ALTER TABLE scenes DROP COLUMN quest;",
        );

        assert!(!db.schema().scene_quest_column_present);
        let catalog = db.get_quest_catalog().unwrap().unwrap();
        assert_eq!(catalog.scene_quests.get("S1"), None);
    }

    #[test]
    fn topic_infos_take_the_quest_of_their_topic_and_packages_their_owner_quest() {
        let catalog = catalog(
            "INSERT INTO dialog_topics (form_key, quest) VALUES ('T1', 'Q1'), ('T2', NULL);
             INSERT INTO topic_infos (form_key, topic) VALUES ('I1', 'T1'), ('I2', 'T2');
             INSERT INTO packages (form_key, owner_quest) VALUES ('P1', 'Q1'), ('P2', NULL);",
        )
        .unwrap();

        assert_eq!(catalog.topic_info_quests.get("I1"), Some(Some("Q1")));
        assert_eq!(catalog.topic_info_quests.get("I2"), Some(None));
        assert_eq!(catalog.topic_info_quests.get("T1"), None);
        assert_eq!(catalog.package_quests.get("P1"), Some(Some("Q1")));
        assert_eq!(catalog.package_quests.get("P2"), Some(None));
        assert_eq!(catalog.package_quests.get("P3"), None);
    }

    #[test]
    fn a_database_without_the_topic_and_package_owner_columns_knows_no_topic_info_or_package() {
        let db = database_with(
            "INSERT INTO dialog_topics (form_key) VALUES ('T1');
             INSERT INTO packages (form_key) VALUES ('P1');
             INSERT INTO topic_infos (form_key, topic) VALUES ('I1', 'T1');
             ALTER TABLE dialog_topics DROP COLUMN quest;
             DROP TABLE topic_infos;
             DROP TABLE info_responses;
             DROP TABLE topic_info_conditions;
             ALTER TABLE packages DROP COLUMN owner_quest;",
        );

        assert!(!db.schema().topic_info_quest_columns_present);
        assert!(!db.schema().package_owner_quest_column_present);
        let catalog = db.get_quest_catalog().unwrap().unwrap();
        assert_eq!(catalog.package_quests.get("P1"), None);
        assert_eq!(catalog.topic_info_quests, OwnerQuests::default());
    }

    #[test]
    fn an_empty_database_gives_an_empty_catalog() {
        assert_eq!(catalog("").unwrap(), QuestCatalog::default());
    }

    #[test]
    fn a_log_entry_of_a_stage_the_quest_lacks_is_rejected() {
        let error = catalog_error(&with_quest(
            "INSERT INTO quest_log_entries (id, quest, stage, entry_index, flags) VALUES (1, 'Q1', 10, 0, 0);",
        ));

        assert!(
            error.contains("log entry 0") && error.contains("stage"),
            "{error}"
        );
    }

    #[test]
    fn an_objective_target_of_an_objective_the_quest_lacks_is_rejected() {
        let error = catalog_error(&with_quest(
            "INSERT INTO quest_objective_targets (id, quest, objective, ord, alias, flags) VALUES (1, 'Q1', 10, 0, 1, 0);",
        ));

        assert!(
            error.contains("objective 10") && error.contains("target 0"),
            "{error}"
        );
    }

    #[test]
    fn a_stage_of_an_unknown_quest_is_rejected() {
        let error =
            catalog_error("INSERT INTO quest_stages (quest, stage, flags) VALUES ('NOPE', 1, 0);");

        assert!(error.contains("NOPE"), "{error}");
    }

    #[test]
    fn conditions_of_an_unknown_owner_are_rejected_naming_the_table() {
        let error = catalog_error(&format!(
            "INSERT INTO quest_alias_conditions (alias_row, {}) VALUES (99, 0, 56, 0, 0, 0, 1.0, 0);",
            condition_columns()
        ));

        assert!(
            error.contains("quest alias conditions") && error.contains("99"),
            "{error}"
        );
    }

    #[test]
    fn a_fill_type_without_its_data_is_rejected_naming_the_column() {
        let error = catalog_error(&with_quest(&alias_insert(
            1,
            5,
            0,
            "reference",
            "forced",
            "",
        )));

        assert!(error.contains("forced_ref is NULL"), "{error}");
    }

    #[test]
    fn an_unknown_fill_type_is_rejected() {
        let error = catalog_error(&with_quest(&alias_insert(
            1,
            5,
            0,
            "reference",
            "teleport",
            "",
        )));

        assert!(error.contains("teleport"), "{error}");
    }

    #[test]
    fn a_fill_the_alias_kind_cannot_have_is_rejected() {
        let location_forced = alias_insert(
            1,
            5,
            0,
            "location",
            "forced",
            "UPDATE quest_aliases SET forced_ref = 'REF' WHERE id = 1;",
        );
        let collection_location = alias_insert(
            2,
            6,
            1,
            "collection",
            "specific_location",
            "UPDATE quest_aliases SET specific_location = 'LOC' WHERE id = 2;",
        );

        assert!(catalog_error(&with_quest(&location_forced)).contains("cannot have the fill"));
        assert!(catalog_error(&with_quest(&collection_location)).contains("cannot have the fill"));
    }

    #[test]
    fn an_unknown_alias_kind_is_rejected() {
        let error = catalog_error(&with_quest(&alias_insert(1, 5, 0, "hologram", "none", "")));

        assert!(error.contains("hologram"), "{error}");
    }

    #[test]
    fn a_quest_priority_outside_a_byte_is_rejected_naming_the_quest() {
        let error = catalog_error(
            "INSERT INTO quests (form_key, priority, flags) VALUES ('QBIG', 300, 0);",
        );

        assert!(
            error.contains("QBIG") && error.contains("priority 300"),
            "{error}"
        );
    }

    #[test]
    fn a_grid_entry_with_one_coordinate_is_rejected() {
        let error = catalog_error(
            "INSERT INTO location_ref_entries (id, location, list, ord, grid_x) VALUES (1, 'L1', 'static', 0, 4);",
        );

        assert!(error.contains("grid_x and grid_y"), "{error}");
    }

    #[test]
    fn an_unknown_alias_form_kind_is_rejected() {
        let error = catalog_error(&with_quest(&format!(
            "{} INSERT INTO quest_alias_forms (alias_row, kind, ord, form) VALUES (1, 'gizmo', 0, 'F');",
            alias_insert(1, 5, 0, "reference", "none", "")
        )));

        assert!(error.contains("gizmo"), "{error}");
    }

    #[test]
    fn a_database_without_the_quest_tables_has_no_quest_catalog() {
        let tables = [
            "quest_dialogue_conditions",
            "quest_event_conditions",
            "quest_log_entry_conditions",
            "quest_objective_target_conditions",
            "quest_alias_conditions",
            "quest_alias_forms",
            "quest_alias_linked_aliases",
            "quest_aliases",
            "quest_objective_targets",
            "quest_objectives",
            "quest_log_entries",
            "quest_stages",
            "quest_text_globals",
            "placed_location_ref_types",
            "location_ref_entries",
        ];
        let mut drops = String::new();
        for table in tables {
            write!(drops, "DROP TABLE {table};").unwrap();
        }
        drops.push_str("ALTER TABLE quests DROP COLUMN event;");

        let db = database_with(&drops);

        assert!(!db.schema().quest_tables_present);
        assert!(db.get_quest_catalog().unwrap().is_none());
    }

    #[test]
    fn a_database_with_only_some_quest_tables_is_rejected_naming_the_missing_one() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(include_str!(
            "../../../../installer/file_converters/esm_schema.sql"
        ))
        .unwrap();
        conn.execute_batch("DROP TABLE quest_alias_forms;").unwrap();

        let error = crate::assets::db::schema::DbSchema::detect(&conn)
            .unwrap_err()
            .to_string();

        assert!(
            error.contains("quest_alias_forms") && error.contains("half converted"),
            "{error}"
        );
    }

    #[test]
    fn a_quest_table_with_only_some_of_its_columns_is_rejected() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(include_str!(
            "../../../../installer/file_converters/esm_schema.sql"
        ))
        .unwrap();
        conn.execute_batch("ALTER TABLE quest_stages DROP COLUMN flags;")
            .unwrap();

        let error = crate::assets::db::schema::DbSchema::detect(&conn)
            .unwrap_err()
            .to_string();

        assert!(
            error.contains("quest_stages") && error.contains("flags"),
            "{error}"
        );
    }
}
