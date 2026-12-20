//! The scenes (SCEN) as the installer stores them, and the dialogue the scenes' lines read: each
//! topic's INFOs in record order with their flags, conditions and responses. Field meanings follow
//! xEdit's `wbDefinitionsFO4.pas` (`RegisterRecordDef(SCEN ...)`, `INFO`).

use std::collections::HashMap;

use rusqlite::Connection;

use super::conditions::{Condition, load_conditions};
use super::rows::{collect_rows, narrow, real32};
use super::schema::DbSchema;

/// The separator of the owner key the composite condition owners are grouped by.
const OWNER_SEPARATOR: &str = "|";

/// INFO `ENAM` bit 13, "Audio Output Override": the INFO's `ONAM` applies.
const INFO_AUDIO_OUTPUT_OVERRIDE: u32 = 0x2000;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SceneCatalog {
    /// By scene form key.
    pub scenes: HashMap<String, Scene>,
    /// By topic form key: its INFOs in record order.
    pub topics: HashMap<String, Vec<TopicInfo>>,
    pub voice_defaults: VoiceDefaults,
}

/// The default objects (`DOBJ` of the default object manager) a scene line falls back to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VoiceDefaults {
    /// `PVMA`, Player Voice Male.
    pub player_male_voice: Option<String>,
    /// `PVFA`, Player Voice Female.
    pub player_female_voice: Option<String>,
    /// `DDSC`, Dialogue Voice Category.
    pub dialogue_category: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Scene {
    pub form_key: String,
    pub editor_id: Option<String>,
    /// The parent quest (`PNAM`): the quest every stage of the scene belongs to.
    pub quest: Option<String>,
    /// `FNAM`.
    pub flags: u32,
    /// `SCQS` On Begin.
    pub stage_on_begin: Option<u16>,
    /// `SCQS` On End.
    pub stage_on_end: Option<u16>,
    pub conditions: Vec<Condition>,
    pub phases: Vec<ScenePhase>,
    pub actions: Vec<SceneAction>,
}

/// The names of the scene `FNAM` bits, from xEdit's `wbDefinitionsFO4.pas`
/// (<https://github.com/TES5Edit/TES5Edit/blob/dev-4.1.6/Core/wbDefinitionsFO4.pas>).
const SCENE_FLAG_NAMES: [&str; 13] = [
    "Begin on Quest Start",
    "Stop on Quest End",
    "Show All Text",
    "Repeat Conditions While True",
    "Interruptible",
    "Has Player Dialogue",
    "Prevent Player Exit Dialogue",
    "Unknown 7",
    "Unknown 8",
    "Pause Actors Current Scenes",
    "Unknown 10",
    "Disable Dialogue Camera",
    "No Follower Idle Chatter",
];

/// The phase `FNAM` bits, from the same xEdit definition.
const PHASE_FLAG_NAMES: [&str; 3] = [
    "Start - WalkAway Phase",
    "Don't Run End Scripts on Scene Jump",
    "Start - Inherit In Templated Scenes",
];

/// Each set bit of `flags` with its name, `Unknown <bit>` past the named ones.
fn named_bits(flags: u32, names: &'static [&'static str]) -> impl Iterator<Item = (u32, String)> {
    (0..u32::BITS)
        .filter(move |&bit| flags & (1 << bit) != 0)
        .map(|bit| {
            let name = names
                .get(bit as usize)
                .map_or_else(|| format!("Unknown {bit}"), |name| (*name).to_owned());
            (bit, name)
        })
}

impl Scene {
    /// `FNAM` bit 1.
    pub const STOP_ON_QUEST_END: u32 = 0x2;

    pub fn stops_on_quest_end(&self) -> bool {
        self.flags & Self::STOP_ON_QUEST_END != 0
    }

    /// The set `FNAM` bits outside `honoured`, with their xEdit names.
    pub fn flags_outside(&self, honoured: u32) -> impl Iterator<Item = (u32, String)> {
        named_bits(self.flags & !honoured, &SCENE_FLAG_NAMES)
    }

    /// The editor id and form key, as log lines name a scene.
    pub fn label(&self) -> String {
        match &self.editor_id {
            Some(editor_id) => format!("{editor_id} {}", self.form_key),
            None => self.form_key.clone(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScenePhase {
    /// `FNAM`.
    pub flags: u32,
    /// `SCQS` On Start.
    pub stage_on_start: Option<u16>,
    /// `SCQS` On Completion.
    pub stage_on_completion: Option<u16>,
    pub start_conditions: Vec<Condition>,
    pub completion_conditions: Vec<Condition>,
}

impl ScenePhase {
    /// The set `FNAM` bits with their xEdit names; the runner honours none of them.
    pub fn set_flags(&self) -> impl Iterator<Item = (u32, String)> {
        named_bits(self.flags, &PHASE_FLAG_NAMES)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SceneAction {
    /// The action's place in the record, which identifies it: its `INAM` index repeats within some
    /// scenes.
    pub ord: u32,
    /// `ALID`: the scene actor, an alias of the scene's quest.
    pub alias_id: i32,
    /// `FNAM`.
    pub flags: u32,
    pub start_phase: u32,
    pub end_phase: u32,
    pub kind: SceneActionKind,
}

impl SceneAction {
    /// `FNAM` bit 16.
    const LOOPING: u32 = 0x1_0000;
    /// `FNAM` bit 19.
    const IGNORE_FOR_COMPLETION: u32 = 0x8_0000;

    pub fn is_looping(&self) -> bool {
        self.flags & Self::LOOPING != 0
    }

    pub fn ignored_for_completion(&self) -> bool {
        self.flags & Self::IGNORE_FOR_COMPLETION != 0
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum SceneActionKind {
    Dialogue(DialogueAction),
    Timer(TimerAction),
    StartScene(Vec<StartSceneTarget>),
    /// A type the engine does not run.
    Other(ActionType),
}

/// `ANAM`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ActionType {
    Dialogue,
    Package,
    Timer,
    PlayerDialogue,
    StartScene,
    NpcResponseDialogue,
    Radio,
}

impl ActionType {
    fn from_raw(value: i64, row: &str) -> anyhow::Result<Self> {
        Ok(match value {
            0 => Self::Dialogue,
            1 => Self::Package,
            2 => Self::Timer,
            3 => Self::PlayerDialogue,
            4 => Self::StartScene,
            5 => Self::NpcResponseDialogue,
            6 => Self::Radio,
            other => anyhow::bail!("{row}: type {other} is no scene action type"),
        })
    }

    /// The name xEdit gives the type.
    pub fn name(self) -> &'static str {
        match self {
            Self::Dialogue => "Dialogue",
            Self::Package => "Package",
            Self::Timer => "Timer",
            Self::PlayerDialogue => "Player Dialogue",
            Self::StartScene => "Start Scene",
            Self::NpcResponseDialogue => "NPC Response Dialogue",
            Self::Radio => "Radio",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DialogueAction {
    /// `DATA`.
    pub topic: Option<String>,
    /// `DMIN`, `DMAX`: the pause between two lines of a looping action.
    pub loop_min: Option<f32>,
    pub loop_max: Option<f32>,
    /// `ONAM`, a sound output model.
    pub audio_output_override: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TimerAction {
    /// `SNAM`, `TNAM`.
    pub max_seconds: Option<f32>,
    pub min_seconds: Option<f32>,
    /// `SCQS`: set when the timer ends.
    pub stage: Option<u16>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StartSceneTarget {
    /// `LCEP`.
    pub scene: Option<String>,
    /// `INTT`.
    pub phase_index: Option<u16>,
    pub conditions: Vec<Condition>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TopicInfo {
    pub form_key: String,
    /// `ENAM` flags.
    pub flags: u32,
    pub conditions: Vec<Condition>,
    pub responses: Vec<InfoResponse>,
    /// The voice type of the INFO's speaker (`ANAM`, an NPC), when it names one.
    pub speaker_voice_type: Option<String>,
    /// `ONAM`, when `ENAM` says the override applies.
    pub output_override: Option<String>,
}

impl TopicInfo {
    /// `ENAM` bit 1.
    const RANDOM: u32 = 0x2;
    /// `ENAM` bit 2.
    const SAY_ONCE: u32 = 0x4;
    /// `ENAM` bit 5.
    const RANDOM_END: u32 = 0x20;

    pub fn is_random(&self) -> bool {
        self.flags & Self::RANDOM != 0
    }

    pub fn says_once(&self) -> bool {
        self.flags & Self::SAY_ONCE != 0
    }

    pub fn ends_random_group(&self) -> bool {
        self.flags & Self::RANDOM_END != 0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InfoResponse {
    /// `TRDA` Response Number.
    pub number: u8,
    /// `WZMD` Stop on Scene End: the line is stopped when its scene ends.
    pub stops_on_scene_end: bool,
}

impl SceneCatalog {
    /// Loads every scene and topic INFO; errors when a row is malformed or names a scene, phase or
    /// action that does not exist. A database without the scene tables or the scene quest column
    /// has no scene, one without the scene dialogue tables no INFO.
    pub(crate) fn from_connection(conn: &Connection, schema: DbSchema) -> anyhow::Result<Self> {
        let scenes = if schema.scene_tables_present && schema.scene_quest_column_present {
            let mut scenes = load_scenes(conn)?;
            load_phases(conn, &mut scenes)?;
            load_actions(conn, &mut scenes)?;
            load_start_scenes(conn, &mut scenes)?;
            scenes
        } else {
            Scenes::new()
        };
        let (topics, voice_defaults) = if schema.scene_dialogue_tables_present {
            (load_topics(conn)?, load_voice_defaults(conn)?)
        } else {
            (HashMap::new(), VoiceDefaults::default())
        };
        Ok(Self {
            scenes,
            topics,
            voice_defaults,
        })
    }

    pub fn scene(&self, form_key: &str) -> Option<&Scene> {
        self.scenes.get(form_key)
    }

    pub fn topic_infos(&self, topic: &str) -> &[TopicInfo] {
        self.topics.get(topic).map_or(&[], Vec::as_slice)
    }
}

type Scenes = HashMap<String, Scene>;

fn stage(value: Option<i64>, column: &str, row: &str) -> anyhow::Result<Option<u16>> {
    value.map(|value| narrow(value, column, row)).transpose()
}

fn owner_key(parts: &[&str]) -> String {
    parts.join(OWNER_SEPARATOR)
}

/// The SQL expression of a composite condition owner, matching [`owner_key`].
fn owner_expression(columns: &[&str]) -> String {
    columns.join(&format!(" || '{OWNER_SEPARATOR}' || "))
}

fn scene_mut<'a>(scenes: &'a mut Scenes, key: &str, row: &str) -> anyhow::Result<&'a mut Scene> {
    scenes
        .get_mut(key)
        .ok_or_else(|| anyhow::anyhow!("{row} names unknown scene {key}"))
}

fn load_scenes(conn: &Connection) -> anyhow::Result<Scenes> {
    let rows = collect_rows(
        conn,
        "SELECT form_key, editor_id, quest, flags, quest_stage_on_begin, quest_stage_on_end FROM scenes",
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, Option<i64>>(4)?,
                row.get::<_, Option<i64>>(5)?,
            ))
        },
    )?;
    let mut conditions: HashMap<String, Vec<Condition>> =
        load_conditions(conn, "scene_conditions", "scene", "scene")?;
    let mut scenes = Scenes::new();
    for (form_key, editor_id, quest, flags, on_begin, on_end) in rows {
        let row = format!("scene {form_key}");
        let scene = Scene {
            editor_id,
            quest,
            flags: narrow(flags, "flags", &row)?,
            stage_on_begin: stage(on_begin, "quest_stage_on_begin", &row)?,
            stage_on_end: stage(on_end, "quest_stage_on_end", &row)?,
            conditions: conditions.remove(&form_key).unwrap_or_default(),
            phases: Vec::new(),
            actions: Vec::new(),
            form_key: form_key.clone(),
        };
        scenes.insert(form_key, scene);
    }
    Ok(scenes)
}

fn load_phases(conn: &Connection, scenes: &mut Scenes) -> anyhow::Result<()> {
    let rows = collect_rows(
        conn,
        "SELECT scene, phase_index, stage_on_start, stage_on_completion, flags FROM scene_phases \
         ORDER BY scene, phase_index",
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, Option<i64>>(2)?,
                row.get::<_, Option<i64>>(3)?,
                row.get::<_, i64>(4)?,
            ))
        },
    )?;
    let mut conditions: HashMap<String, Vec<Condition>> = load_conditions(
        conn,
        "scene_phase_conditions",
        &owner_expression(&["scene", "phase_index", "kind"]),
        "scene phase",
    )?;
    for (scene_key, index, on_start, on_completion, flags) in rows {
        let row = format!("scene {scene_key} phase {index}");
        let scene = scene_mut(scenes, &scene_key, &row)?;
        if usize::try_from(index).ok() != Some(scene.phases.len()) {
            anyhow::bail!("{row}: the phases before it are missing");
        }
        let mut take = |kind: &str| {
            conditions
                .remove(&owner_key(&[&scene_key, &index.to_string(), kind]))
                .unwrap_or_default()
        };
        let phase = ScenePhase {
            flags: narrow(flags, "flags", &row)?,
            stage_on_start: stage(on_start, "stage_on_start", &row)?,
            stage_on_completion: stage(on_completion, "stage_on_completion", &row)?,
            start_conditions: take("start"),
            completion_conditions: take("completion"),
        };
        scene.phases.push(phase);
    }
    if let Some(owner) = conditions.keys().next() {
        anyhow::bail!("scene phase condition owner {owner} names no scene phase");
    }
    Ok(())
}

struct ActionRow {
    scene: String,
    ord: i64,
    kind: i64,
    alias_id: i64,
    flags: i64,
    start_phase: i64,
    end_phase: i64,
    topic: Option<String>,
    loop_max: Option<f64>,
    loop_min: Option<f64>,
    audio_output_override: Option<String>,
    timer_max: Option<f64>,
    timer_min: Option<f64>,
    timer_stage: Option<i64>,
}

fn load_actions(conn: &Connection, scenes: &mut Scenes) -> anyhow::Result<()> {
    let rows = collect_rows(
        conn,
        "SELECT scene, ord, type, alias_id, flags, start_phase, end_phase, topic, loop_max, loop_min, \
         audio_output_override, timer_max, timer_min, timer_stage FROM scene_actions ORDER BY scene, ord",
        |row| {
            Ok(ActionRow {
                scene: row.get(0)?,
                ord: row.get(1)?,
                kind: row.get(2)?,
                alias_id: row.get(3)?,
                flags: row.get(4)?,
                start_phase: row.get(5)?,
                end_phase: row.get(6)?,
                topic: row.get(7)?,
                loop_max: row.get(8)?,
                loop_min: row.get(9)?,
                audio_output_override: row.get(10)?,
                timer_max: row.get(11)?,
                timer_min: row.get(12)?,
                timer_stage: row.get(13)?,
            })
        },
    )?;
    for action in rows {
        let row = format!("scene {} action {}", action.scene, action.ord);
        let scene = scene_mut(scenes, &action.scene, &row)?;
        if usize::try_from(action.ord).ok() != Some(scene.actions.len()) {
            anyhow::bail!("{row}: the actions before it are missing");
        }
        let kind = match ActionType::from_raw(action.kind, &row)? {
            ActionType::Dialogue => SceneActionKind::Dialogue(DialogueAction {
                topic: action.topic,
                loop_min: action.loop_min.map(real32),
                loop_max: action.loop_max.map(real32),
                audio_output_override: action.audio_output_override,
            }),
            ActionType::Timer => SceneActionKind::Timer(TimerAction {
                max_seconds: action.timer_max.map(real32),
                min_seconds: action.timer_min.map(real32),
                stage: stage(action.timer_stage, "timer_stage", &row)?,
            }),
            ActionType::StartScene => SceneActionKind::StartScene(Vec::new()),
            other => SceneActionKind::Other(other),
        };
        let parsed = SceneAction {
            ord: narrow(action.ord, "ord", &row)?,
            alias_id: narrow(action.alias_id, "alias_id", &row)?,
            flags: narrow(action.flags, "flags", &row)?,
            start_phase: narrow(action.start_phase, "start_phase", &row)?,
            end_phase: narrow(action.end_phase, "end_phase", &row)?,
            kind,
        };
        scene.actions.push(parsed);
    }
    Ok(())
}

fn load_start_scenes(conn: &Connection, scenes: &mut Scenes) -> anyhow::Result<()> {
    let rows = collect_rows(
        conn,
        "SELECT scene, action_ord, ord, target_scene, phase_index FROM scene_action_start_scenes \
         ORDER BY scene, action_ord, ord",
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<i64>>(4)?,
            ))
        },
    )?;
    let mut conditions: HashMap<String, Vec<Condition>> = load_conditions(
        conn,
        "scene_action_start_scene_conditions",
        &owner_expression(&["scene", "action_ord", "start_ord"]),
        "scene start scene",
    )?;
    for (scene_key, action_ord, ord, target, phase_index) in rows {
        let row = format!("scene {scene_key} action {action_ord} start scene {ord}");
        let target = StartSceneTarget {
            scene: target,
            phase_index: phase_index
                .map(|value| narrow(value, "phase_index", &row))
                .transpose()?,
            conditions: conditions
                .remove(&owner_key(&[
                    &scene_key,
                    &action_ord.to_string(),
                    &ord.to_string(),
                ]))
                .unwrap_or_default(),
        };
        let position: usize = narrow(action_ord, "action_ord", &row)?;
        let action = scene_mut(scenes, &scene_key, &row)?
            .actions
            .get_mut(position);
        match action.map(|action| &mut action.kind) {
            Some(SceneActionKind::StartScene(targets)) => targets.push(target),
            Some(_) => anyhow::bail!("{row}: the action is no Start Scene action"),
            None => anyhow::bail!("{row}: the scene has no such action"),
        }
    }
    Ok(())
}

/// The response rows of one INFO, with the INFO-level values every row repeats.
#[derive(Default)]
struct InfoRows {
    responses: Vec<InfoResponse>,
    output_override: Option<String>,
    speaker_voice_type: Option<String>,
}

fn load_topics(conn: &Connection) -> anyhow::Result<HashMap<String, Vec<TopicInfo>>> {
    let infos = collect_rows(
        conn,
        "SELECT form_key, topic, flags FROM topic_infos ORDER BY topic, ord",
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        },
    )?;
    let responses = collect_rows(
        conn,
        "SELECT response.info, response.response_number, response.output_override, npc.voice_type, \
         response.stop_on_scene_end \
         FROM info_responses response LEFT JOIN npcs npc ON npc.form_key = response.speaker \
         ORDER BY response.info, response.ord",
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, bool>(4)?,
            ))
        },
    )?;
    let mut conditions: HashMap<String, Vec<Condition>> =
        load_conditions(conn, "topic_info_conditions", "info", "topic info")?;
    let mut by_info: HashMap<String, InfoRows> = HashMap::new();
    for (info, number, output_override, voice_type, stops_on_scene_end) in responses {
        let row = format!("info {info} response {number}");
        let entry = by_info.entry(info).or_default();
        entry.responses.push(InfoResponse {
            number: narrow(number, "response_number", &row)?,
            stops_on_scene_end,
        });
        entry.output_override = output_override;
        entry.speaker_voice_type = voice_type;
    }
    let mut topics: HashMap<String, Vec<TopicInfo>> = HashMap::new();
    for (form_key, topic, flags) in infos {
        let row = format!("topic info {form_key}");
        let flags: u32 = narrow(flags, "flags", &row)?;
        let InfoRows {
            responses,
            output_override,
            speaker_voice_type,
        } = by_info.remove(&form_key).unwrap_or_default();
        topics.entry(topic).or_default().push(TopicInfo {
            conditions: conditions.remove(&form_key).unwrap_or_default(),
            output_override: output_override.filter(|_| flags & INFO_AUDIO_OUTPUT_OVERRIDE != 0),
            form_key,
            flags,
            responses,
            speaker_voice_type,
        });
    }
    Ok(topics)
}

fn load_voice_defaults(conn: &Connection) -> anyhow::Result<VoiceDefaults> {
    let slots = collect_rows(
        conn,
        "SELECT slot, target FROM default_object_slots WHERE slot IN ('PVMA', 'PVFA', 'DDSC')",
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
    )?;
    let mut defaults = VoiceDefaults::default();
    for (slot, target) in slots {
        match slot.as_str() {
            "PVMA" => defaults.player_male_voice = target,
            "PVFA" => defaults.player_female_voice = target,
            _ => defaults.dialogue_category = target,
        }
    }
    Ok(defaults)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::db::test_support::database_with;

    const SCENE: &str = "INSERT INTO scenes (form_key, editor_id, quest, flags, quest_stage_on_begin, quest_stage_on_end) \
         VALUES ('S1', 'ExitScene', 'Q1', 4, NULL, 55);";

    fn catalog(statements: &str) -> anyhow::Result<SceneCatalog> {
        database_with(&format!("{SCENE} {statements}"))
            .get_quest_catalog()
            .map(|catalog| {
                catalog
                    .expect("the real schema carries the quest tables")
                    .scenes
            })
    }

    #[test]
    fn phases_actions_and_start_targets_are_read_with_their_conditions() {
        let catalog = catalog(
            "INSERT INTO scenes (form_key, quest) VALUES ('S2', 'Q1');
             INSERT INTO scene_phases (scene, phase_index, stage_on_start) VALUES ('S1', 0, NULL), ('S1', 1, 40);
             INSERT INTO scene_phase_conditions (scene, phase_index, kind, ord, function, compare_op, or_flag, compare_value, run_on, param1_record, param2_num)
                 VALUES ('S1', 1, 'completion', 0, 59, 0, 0, 1.0, 0, 'Q1', 100);
             INSERT INTO scene_actions (scene, action_index, ord, type, alias_id, flags, start_phase, end_phase, topic, loop_max, loop_min, timer_max)
                 VALUES ('S1', 5, 0, 2, 1, 0, 0, 0, NULL, NULL, NULL, 0.1),
                        ('S1', 3, 1, 0, 1, 65536, 1, 1, 'T1', 30.0, 20.0, NULL),
                        ('S1', 6, 2, 4, 2, 0, 1, 1, NULL, NULL, NULL, NULL),
                        ('S1', 7, 3, 6, 2, 0, 1, 1, NULL, NULL, NULL, NULL);
             INSERT INTO scene_action_start_scenes (scene, action_ord, ord, target_scene, phase_index) VALUES ('S1', 2, 0, 'S2', 1);",
        )
        .unwrap();

        let scene = catalog.scene("S1").unwrap();
        assert_eq!(
            (scene.label(), scene.stage_on_begin, scene.stage_on_end),
            ("ExitScene S1".to_owned(), None, Some(55))
        );
        assert_eq!(
            scene
                .phases
                .iter()
                .map(|phase| (phase.stage_on_start, phase.completion_conditions.len()))
                .collect::<Vec<_>>(),
            [(None, 0), (Some(40), 1)]
        );
        let kinds: Vec<(u32, &SceneActionKind)> = scene
            .actions
            .iter()
            .map(|action| (action.ord, &action.kind))
            .collect();
        assert_eq!(
            kinds,
            [
                (
                    0,
                    &SceneActionKind::Timer(TimerAction {
                        max_seconds: Some(0.1),
                        min_seconds: None,
                        stage: None
                    })
                ),
                (
                    1,
                    &SceneActionKind::Dialogue(DialogueAction {
                        topic: Some("T1".to_owned()),
                        loop_min: Some(20.0),
                        loop_max: Some(30.0),
                        audio_output_override: None
                    })
                ),
                (
                    2,
                    &SceneActionKind::StartScene(vec![StartSceneTarget {
                        scene: Some("S2".to_owned()),
                        phase_index: Some(1),
                        conditions: Vec::new()
                    }])
                ),
                (3, &SceneActionKind::Other(ActionType::Radio)),
            ]
        );
        assert!(scene.actions[1].is_looping());
    }

    #[test]
    fn actions_sharing_an_index_are_kept_apart_and_a_start_target_joins_its_own_action() {
        let catalog = catalog(
            "INSERT INTO scenes (form_key, quest) VALUES ('S2', 'Q1');
             INSERT INTO scene_actions (scene, action_index, ord, type, alias_id, start_phase, end_phase, topic)
                 VALUES ('S1', 9, 0, 0, 9, 3, 3, 'T1'), ('S1', 9, 1, 4, 9, 4, 4, NULL);
             INSERT INTO scene_action_start_scenes (scene, action_ord, ord, target_scene) VALUES ('S1', 1, 0, 'S2');",
        )
        .unwrap();

        let actions = &catalog.scene("S1").unwrap().actions;
        assert_eq!(
            actions
                .iter()
                .map(|action| (action.ord, action.start_phase, &action.kind))
                .collect::<Vec<_>>(),
            [
                (
                    0,
                    3,
                    &SceneActionKind::Dialogue(DialogueAction {
                        topic: Some("T1".to_owned()),
                        loop_min: None,
                        loop_max: None,
                        audio_output_override: None
                    })
                ),
                (
                    1,
                    4,
                    &SceneActionKind::StartScene(vec![StartSceneTarget {
                        scene: Some("S2".to_owned()),
                        phase_index: None,
                        conditions: Vec::new()
                    }])
                ),
            ]
        );
    }

    #[test]
    fn an_action_after_a_gap_in_the_action_places_is_an_error() {
        let error = catalog(
            "INSERT INTO scene_actions (scene, action_index, ord, type, alias_id, start_phase, end_phase)
                 VALUES ('S1', 0, 1, 2, 1, 0, 0);",
        )
        .unwrap_err();

        assert!(
            format!("{error:#}").contains("scene S1 action 1: the actions before it are missing"),
            "{error:#}"
        );
    }

    #[test]
    fn a_topic_lists_its_infos_in_record_order_with_the_speaker_voice_and_the_flagged_override() {
        type InfoSummary<'a> = (&'a str, Vec<(u8, bool)>, Option<&'a str>, Option<&'a str>);

        let catalog = catalog(
            "INSERT INTO npcs (form_key, voice_type) VALUES ('N1', 'V1');
             INSERT INTO topic_infos (form_key, topic, ord, flags) VALUES ('I2', 'T1', 1, 0), ('I1', 'T1', 0, 8192);
             INSERT INTO info_responses (info, response_number, ord, speaker, output_override, stop_on_scene_end)
                 VALUES ('I1', 1, 0, 'N1', 'M1', 0), ('I1', 2, 1, 'N1', 'M1', 1), ('I2', 1, 0, NULL, 'M2', 0);
             INSERT INTO default_object_slots (manager, slot, target) VALUES ('D', 'PVMA', 'VM'), ('D', 'PVFA', 'VF'), ('D', 'DDSC', 'C');",
        )
        .unwrap();

        let infos: Vec<InfoSummary<'_>> = catalog
            .topic_infos("T1")
            .iter()
            .map(|info| {
                (
                    info.form_key.as_str(),
                    info.responses
                        .iter()
                        .map(|response| (response.number, response.stops_on_scene_end))
                        .collect(),
                    info.speaker_voice_type.as_deref(),
                    info.output_override.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            infos,
            [
                ("I1", vec![(1, false), (2, true)], Some("V1"), Some("M1")),
                ("I2", vec![(1, false)], None, None),
            ]
        );
        assert_eq!(
            catalog.voice_defaults,
            VoiceDefaults {
                player_male_voice: Some("VM".to_owned()),
                player_female_voice: Some("VF".to_owned()),
                dialogue_category: Some("C".to_owned()),
            }
        );
    }

    #[test]
    fn a_phase_after_a_gap_in_the_phase_indexes_is_an_error() {
        let error =
            catalog("INSERT INTO scene_phases (scene, phase_index) VALUES ('S1', 1);").unwrap_err();

        assert!(
            format!("{error:#}").contains("scene S1 phase 1: the phases before it are missing"),
            "{error:#}"
        );
    }

    #[test]
    fn a_database_without_the_scene_tables_has_no_scene() {
        let db = database_with(
            "ALTER TABLE scenes DROP COLUMN flags; ALTER TABLE scenes DROP COLUMN quest_stage_on_begin;
             ALTER TABLE scenes DROP COLUMN quest_stage_on_end; ALTER TABLE topic_infos DROP COLUMN ord;
             ALTER TABLE topic_infos DROP COLUMN flags; DROP TABLE scene_phases; DROP TABLE scene_actions;
             DROP TABLE scene_action_start_scenes; DROP TABLE info_responses; DROP TABLE scene_conditions;
             DROP TABLE scene_phase_conditions; DROP TABLE scene_action_start_scene_conditions;
             DROP TABLE topic_info_conditions;",
        );

        let catalog = db.get_quest_catalog().unwrap().unwrap();

        assert!(!db.schema().scene_tables_present);
        assert!(!db.schema().scene_dialogue_tables_present);
        assert_eq!(catalog.scenes, SceneCatalog::default());
    }
}
