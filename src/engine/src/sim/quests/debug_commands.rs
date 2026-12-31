//! The debug switches for quests: a small command list (the `OPENFO4_QUESTS` switch and the
//! developer menu run it), and a JSON dump of the quest state.

use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};

use super::commands::QuestCommand;
use super::events::{StoryEvent, StoryEventCode};
use super::keys::{FormRef, LocationKey, QuestKey, RefKey, RefScriptType, ScriptRef};
use super::script_vars::ScriptContext;
use super::seam::QuestStateView;
use super::state::AliasContent;
use crate::assets::db::quests::Quest;
use crate::sim::SimWorld;

/// One debug operation. A quest is named by editor id or by form key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DebugQuestCommand {
    Start(String),
    Stop(String),
    SetStage {
        quest: String,
        stage: i32,
    },
    ShowObjective {
        quest: String,
        objective: i32,
    },
    CompleteObjective {
        quest: String,
        objective: i32,
    },
    FailObjective {
        quest: String,
        objective: i32,
    },
    CompleteQuest(String),
    FailQuest(String),
    SetActive(String),
    /// Holds back the commands after it; only the timed runner can carry it out.
    Wait(Duration),
    /// Raises a story event as if the engine had.
    StoryEvent(DebugStoryEvent),
    /// Writes the state of every quest that has any as JSON.
    Dump(PathBuf),
}

impl DebugQuestCommand {
    /// The quest the command names, as typed.
    pub fn quest(&self) -> Option<&str> {
        match self {
            Self::Start(quest)
            | Self::Stop(quest)
            | Self::CompleteQuest(quest)
            | Self::FailQuest(quest)
            | Self::SetActive(quest)
            | Self::SetStage { quest, .. }
            | Self::ShowObjective { quest, .. }
            | Self::CompleteObjective { quest, .. }
            | Self::FailObjective { quest, .. } => Some(quest),
            Self::Wait(_) | Self::StoryEvent(_) | Self::Dump(_) => None,
        }
    }
}

/// A story event as typed: references and locations by form key, resolved when it runs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DebugStoryEvent {
    pub code: [u8; 4],
    pub k1: Option<String>,
    pub l1: Option<String>,
    pub l2: Option<String>,
    pub r1: Option<String>,
    pub r2: Option<String>,
    pub f1: Option<FormRef>,
    pub v1: Option<i32>,
    pub v2: Option<i32>,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DebugCommandError {
    #[error("unknown command {0:?}")]
    UnknownCommand(String),
    #[error("{command} needs {expected}")]
    MissingArgument {
        command: &'static str,
        expected: &'static str,
    },
    #[error("{command}: unexpected {extra:?} after the arguments")]
    ExtraArgument {
        command: &'static str,
        extra: String,
    },
    #[error("{command}: {value:?} is not a whole number that fits in 32 bits")]
    NotANumber {
        command: &'static str,
        value: String,
    },
    #[error("wait: {0:?} is not a number of seconds, zero or more")]
    BadWait(String),
    #[error("wait cannot run outside the timed runner")]
    WaitWithoutRunner,
    #[error("storyevent: {0:?} is not a four-letter event code")]
    BadEventCode(String),
    #[error("storyevent: {0:?} is not <member>=<value>")]
    BadMember(String),
    #[error("storyevent: no member {0:?}; the members are K1 L1 L2 R1 R2 F1 V1 V2")]
    UnknownMember(String),
    #[error("storyevent: member {0} given twice")]
    DuplicateMember(String),
    #[error("storyevent: F1 {0:?} is not <RECD>/<form key>")]
    BadForm(String),
    #[error("no quest {0:?}, by editor id or form key")]
    UnknownQuest(String),
    #[error("the quest system refused: {0}")]
    Refused(String),
    #[error("cannot write the dump to {path}: {message}")]
    DumpFailed { path: String, message: String },
}

/// Splits the script at `;` and parses each command. A command that does not parse is an `Err`
/// in its place, so the others still run.
pub fn parse_debug_script(script: &str) -> Vec<Result<DebugQuestCommand, DebugCommandError>> {
    script
        .split(';')
        .map(str::trim)
        .filter(|command| !command.is_empty())
        .map(parse_command)
        .collect()
}

fn parse_command(text: &str) -> Result<DebugQuestCommand, DebugCommandError> {
    let (verb, arguments) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    let arguments = arguments.trim();
    match verb.to_ascii_lowercase().as_str() {
        "start" => Ok(DebugQuestCommand::Start(one_quest("start", arguments)?)),
        "stop" => Ok(DebugQuestCommand::Stop(one_quest("stop", arguments)?)),
        "setstage" => {
            let (quest, stage) = quest_and_number("setstage", "<quest> <stage>", arguments)?;
            Ok(DebugQuestCommand::SetStage { quest, stage })
        }
        "showobjective" => {
            let (quest, objective) =
                quest_and_number("showobjective", "<quest> <objective>", arguments)?;
            Ok(DebugQuestCommand::ShowObjective { quest, objective })
        }
        "completeobjective" => {
            let (quest, objective) =
                quest_and_number("completeobjective", "<quest> <objective>", arguments)?;
            Ok(DebugQuestCommand::CompleteObjective { quest, objective })
        }
        "failobjective" => {
            let (quest, objective) =
                quest_and_number("failobjective", "<quest> <objective>", arguments)?;
            Ok(DebugQuestCommand::FailObjective { quest, objective })
        }
        "completequest" => Ok(DebugQuestCommand::CompleteQuest(one_quest(
            "completequest",
            arguments,
        )?)),
        "failquest" => Ok(DebugQuestCommand::FailQuest(one_quest(
            "failquest",
            arguments,
        )?)),
        "setactive" => Ok(DebugQuestCommand::SetActive(one_quest(
            "setactive",
            arguments,
        )?)),
        "wait" => parse_wait(arguments).map(DebugQuestCommand::Wait),
        "storyevent" => parse_story_event(arguments).map(DebugQuestCommand::StoryEvent),
        "dump" if arguments.is_empty() => Err(DebugCommandError::MissingArgument {
            command: "dump",
            expected: "<path>",
        }),
        // The rest of the command is the path, so it may hold spaces but no `;`.
        "dump" => Ok(DebugQuestCommand::Dump(PathBuf::from(arguments))),
        _ => Err(DebugCommandError::UnknownCommand(verb.to_owned())),
    }
}

fn parse_wait(arguments: &str) -> Result<Duration, DebugCommandError> {
    let seconds = arguments
        .parse::<f64>()
        .ok()
        .filter(|seconds| seconds.is_finite());
    seconds
        .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok())
        .ok_or_else(|| {
            if arguments.is_empty() {
                DebugCommandError::MissingArgument {
                    command: "wait",
                    expected: "<seconds>",
                }
            } else {
                DebugCommandError::BadWait(arguments.to_owned())
            }
        })
}

fn parse_story_event(arguments: &str) -> Result<DebugStoryEvent, DebugCommandError> {
    let mut words = arguments.split_whitespace();
    let code = words.next().ok_or(DebugCommandError::MissingArgument {
        command: "storyevent",
        expected: "<CODE> [<member>=<value>...]",
    })?;
    let code: [u8; 4] = code
        .to_ascii_uppercase()
        .as_bytes()
        .try_into()
        .ok()
        .filter(|code: &[u8; 4]| code.iter().all(u8::is_ascii_alphabetic))
        .ok_or_else(|| DebugCommandError::BadEventCode(code.to_owned()))?;
    let mut event = DebugStoryEvent {
        code,
        ..DebugStoryEvent::default()
    };
    for word in words {
        let (member, value) = word
            .split_once('=')
            .ok_or_else(|| DebugCommandError::BadMember(word.to_owned()))?;
        let member = member.to_ascii_uppercase();
        match member.as_str() {
            "K1" => put(&mut event.k1, text_member(value, word)?, &member)?,
            "L1" => put(&mut event.l1, text_member(value, word)?, &member)?,
            "L2" => put(&mut event.l2, text_member(value, word)?, &member)?,
            "R1" => put(&mut event.r1, text_member(value, word)?, &member)?,
            "R2" => put(&mut event.r2, text_member(value, word)?, &member)?,
            "F1" => put(&mut event.f1, form(value)?, &member)?,
            "V1" => put(&mut event.v1, event_value(value)?, &member)?,
            "V2" => put(&mut event.v2, event_value(value)?, &member)?,
            _ => return Err(DebugCommandError::UnknownMember(member)),
        }
    }
    Ok(event)
}

fn put<T>(slot: &mut Option<T>, value: T, member: &str) -> Result<(), DebugCommandError> {
    if slot.replace(value).is_some() {
        return Err(DebugCommandError::DuplicateMember(member.to_owned()));
    }
    Ok(())
}

fn text_member(value: &str, word: &str) -> Result<String, DebugCommandError> {
    if value.is_empty() {
        return Err(DebugCommandError::BadMember(word.to_owned()));
    }
    Ok(value.to_owned())
}

fn event_value(text: &str) -> Result<i32, DebugCommandError> {
    text.parse().map_err(|_| DebugCommandError::NotANumber {
        command: "storyevent",
        value: text.to_owned(),
    })
}

fn form(text: &str) -> Result<FormRef, DebugCommandError> {
    let bad = || DebugCommandError::BadForm(text.to_owned());
    let (record, key) = text.split_once('/').ok_or_else(bad)?;
    let record: [u8; 4] = record
        .to_ascii_uppercase()
        .as_bytes()
        .try_into()
        .ok()
        .filter(|record: &[u8; 4]| record.iter().all(u8::is_ascii_alphabetic))
        .ok_or_else(bad)?;
    if key.is_empty() {
        return Err(bad());
    }
    Ok(FormRef {
        key: key.to_owned(),
        record,
    })
}

fn one_quest(command: &'static str, arguments: &str) -> Result<String, DebugCommandError> {
    let mut words = arguments.split_whitespace();
    let quest = words.next().ok_or(DebugCommandError::MissingArgument {
        command,
        expected: "<quest>",
    })?;
    no_more(command, words.next())?;
    Ok(quest.to_owned())
}

fn quest_and_number(
    command: &'static str,
    expected: &'static str,
    arguments: &str,
) -> Result<(String, i32), DebugCommandError> {
    let missing = DebugCommandError::MissingArgument { command, expected };
    let mut words = arguments.split_whitespace();
    let quest = words.next().ok_or(missing.clone())?;
    let number = words.next().ok_or(missing)?;
    no_more(command, words.next())?;
    let number = number.parse().map_err(|_| DebugCommandError::NotANumber {
        command,
        value: number.to_owned(),
    })?;
    Ok((quest.to_owned(), number))
}

fn no_more(command: &'static str, extra: Option<&str>) -> Result<(), DebugCommandError> {
    match extra {
        None => Ok(()),
        Some(extra) => Err(DebugCommandError::ExtraArgument {
            command,
            extra: extra.to_owned(),
        }),
    }
}

/// One catalog quest with its live state.
pub struct QuestOverviewRow<'a> {
    pub quest: &'a Quest,
    pub state: QuestStateView<'a>,
}

impl QuestOverviewRow<'_> {
    /// Whether the quest ever ran or changed in this session.
    pub fn has_progress(&self) -> bool {
        let state = &self.state;
        state.running
            || state.completed
            || state.failed
            || !state.stages_done.is_empty()
            || !state.objectives.is_empty()
    }
}

impl SimWorld {
    /// Every catalog quest with its state, in form key order.
    pub fn quest_overview(&self) -> impl Iterator<Item = QuestOverviewRow<'_>> {
        self.quests.catalog().quests.values().filter_map(|quest| {
            let state = self
                .quests
                .state_view(&QuestKey::new(quest.form_key.as_str()))?;
            Some(QuestOverviewRow { quest, state })
        })
    }

    /// Runs the commands of the script one after the other; a command that fails is logged and
    /// the rest still run.
    pub fn run_quest_debug_script(&mut self, script: &str) {
        for parsed in parse_debug_script(script) {
            let result = parsed.and_then(|command| self.run_quest_debug(&command));
            if let Err(error) = result {
                tracing::warn!("quests: debug command failed: {error}");
            }
        }
    }

    /// Runs one command; a refusal by the quest system is an `Err`.
    pub fn run_quest_debug(
        &mut self,
        command: &DebugQuestCommand,
    ) -> Result<(), DebugCommandError> {
        let quest_command = match command {
            DebugQuestCommand::Start(quest) => QuestCommand::Start(self.debug_quest(quest)?),
            DebugQuestCommand::Stop(quest) => QuestCommand::Stop(self.debug_quest(quest)?),
            DebugQuestCommand::SetStage { quest, stage } => QuestCommand::SetStage {
                quest: self.debug_quest(quest)?,
                stage: *stage,
            },
            DebugQuestCommand::ShowObjective { quest, objective } => {
                QuestCommand::SetObjectiveDisplayed {
                    quest: self.debug_quest(quest)?,
                    objective: *objective,
                    displayed: true,
                }
            }
            DebugQuestCommand::CompleteObjective { quest, objective } => {
                QuestCommand::SetObjectiveCompleted {
                    quest: self.debug_quest(quest)?,
                    objective: *objective,
                    completed: true,
                }
            }
            DebugQuestCommand::FailObjective { quest, objective } => {
                QuestCommand::SetObjectiveFailed {
                    quest: self.debug_quest(quest)?,
                    objective: *objective,
                    failed: true,
                }
            }
            DebugQuestCommand::CompleteQuest(quest) => {
                QuestCommand::CompleteQuest(self.unended_debug_quest(quest)?)
            }
            DebugQuestCommand::FailQuest(quest) => {
                QuestCommand::FailQuest(self.unended_debug_quest(quest)?)
            }
            DebugQuestCommand::SetActive(quest) => QuestCommand::SetActive {
                quest: self.debug_quest(quest)?,
                active: true,
            },
            DebugQuestCommand::Wait(_) => return Err(DebugCommandError::WaitWithoutRunner),
            DebugQuestCommand::StoryEvent(typed) => return self.raise_typed_story_event(typed),
            DebugQuestCommand::Dump(path) => return self.write_quest_dump(path),
        };
        self.try_apply_quest(&quest_command)
            .map_err(DebugCommandError::Refused)
    }

    fn raise_typed_story_event(
        &mut self,
        typed: &DebugStoryEvent,
    ) -> Result<(), DebugCommandError> {
        let reference = |sim: &Self, key: &Option<String>| {
            key.as_ref().map(|key| {
                let key = RefKey::new(key.as_str());
                let script_type = sim
                    .ref_script_type(&key)
                    .unwrap_or(RefScriptType::ObjectReference);
                ScriptRef { key, script_type }
            })
        };
        let event = StoryEvent {
            code: StoryEventCode(typed.code),
            r1: reference(self, &typed.r1),
            r2: reference(self, &typed.r2),
            l1: typed.l1.as_deref().map(LocationKey::new),
            l2: typed.l2.as_deref().map(LocationKey::new),
            k1: typed.k1.clone(),
            f1: typed.f1.clone(),
            v1: typed.v1,
            v2: typed.v2,
        };
        let report = self
            .raise_story_event(&event, &ScriptContext::without_scripts())
            .map_err(|error| DebugCommandError::Refused(error.to_string()))?;
        let started: Vec<&str> = report.started.iter().map(QuestKey::as_str).collect();
        tracing::info!(
            "quests: story event {}: started {started:?}, {} nodes stopped",
            String::from_utf8_lossy(&typed.code),
            report.blocked.len()
        );
        Ok(())
    }

    pub(crate) fn debug_quest(&self, name: &str) -> Result<QuestKey, DebugCommandError> {
        self.quest_key_by_editor_id(name)
            .or_else(|| {
                let quest = self.quests.catalog().quest(name)?;
                Some(QuestKey::new(quest.form_key.as_str()))
            })
            .ok_or_else(|| DebugCommandError::UnknownQuest(name.to_owned()))
    }

    /// The quest, if it neither completed nor failed yet. The quest system lets a quest end both
    /// ways; the switch refuses a second ending so a capture never shows that state by accident.
    fn unended_debug_quest(&self, name: &str) -> Result<QuestKey, DebugCommandError> {
        let key = self.debug_quest(name)?;
        let state = self.quests.state_view(&key);
        let ended = match state {
            Some(state) if state.completed => Some("completed"),
            Some(state) if state.failed => Some("failed"),
            _ => None,
        };
        match ended {
            Some(how) => Err(DebugCommandError::Refused(format!(
                "the quest {name} has already {how}"
            ))),
            None => Ok(key),
        }
    }

    fn write_quest_dump(&self, path: &std::path::Path) -> Result<(), DebugCommandError> {
        let failed = |message: String| DebugCommandError::DumpFailed {
            path: path.display().to_string(),
            message,
        };
        let text = serde_json::to_string_pretty(&self.quest_dump())
            .map_err(|error| failed(error.to_string()))?;
        std::fs::write(path, text).map_err(|error| failed(error.to_string()))?;
        tracing::info!("quests: state written to {}", path.display());
        Ok(())
    }

    /// The state of every quest that ran or changed, in form key order; also the capture format
    /// the ledger compares.
    pub fn quest_dump(&self) -> Value {
        let quests: Vec<Value> = self
            .quest_overview()
            .filter(QuestOverviewRow::has_progress)
            .map(|row| quest_json(&row))
            .collect();
        json!({ "quests": quests })
    }
}

fn quest_json(row: &QuestOverviewRow<'_>) -> Value {
    let QuestOverviewRow { quest, state } = row;
    let objectives: Vec<Value> = state
        .objectives
        .iter()
        .map(|(index, flags)| {
            json!({
                "index": index,
                "displayed": flags.displayed,
                "completed": flags.completed,
                "failed": flags.failed,
            })
        })
        .collect();
    let shown_entries: serde_json::Map<String, Value> = state
        .shown_entries
        .iter()
        .map(|(stage, entry)| (stage.to_string(), json!(entry)))
        .collect();
    let aliases: Vec<Value> = state
        .aliases
        .iter()
        .map(|(alias_id, content)| {
            let name = quest
                .aliases
                .get(alias_id)
                .and_then(|alias| alias.name.as_deref());
            json!({ "id": alias_id, "name": name, "content": content_json(content) })
        })
        .collect();
    json!({
        "form_key": quest.form_key,
        "editor_id": quest.editor_id,
        "name": quest.name,
        "running": state.running,
        "completed": state.completed,
        "failed": state.failed,
        "active": state.active,
        "current_stage": state.current_stage,
        "stages_done": state.stages_done,
        "shown_entries": shown_entries,
        "objectives": objectives,
        "aliases": aliases,
    })
}

/// The alias content as JSON.
fn content_json(content: &AliasContent) -> Value {
    match content {
        AliasContent::Ref(reference) => {
            json!({ "reference": reference.key.as_str(), "type": format!("{:?}", reference.script_type) })
        }
        AliasContent::Location(location) => json!({ "location": location.as_str() }),
        AliasContent::Collection(references) => json!({
            "collection": references
                .iter()
                .map(|reference| reference.key.as_str())
                .collect::<Vec<_>>()
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(script: &str) -> Vec<DebugQuestCommand> {
        parse_debug_script(script)
            .into_iter()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    #[test]
    fn every_command_that_names_a_quest_reports_it_and_the_others_name_none() {
        let named = ok(
            "start A; stop B; setstage C 1; showobjective D 2; completeobjective E 3;
             failobjective F 4; completequest G; failquest H; setactive I",
        );
        let unnamed = ok("wait 1; dump out/state.json; storyevent ABCD");

        assert_eq!(
            named
                .iter()
                .map(DebugQuestCommand::quest)
                .collect::<Vec<_>>(),
            [
                Some("A"),
                Some("B"),
                Some("C"),
                Some("D"),
                Some("E"),
                Some("F"),
                Some("G"),
                Some("H"),
                Some("I"),
            ]
        );
        assert!(unnamed.iter().all(|command| command.quest().is_none()));
    }

    #[test]
    fn every_command_parses_and_the_verb_is_not_case_sensitive() {
        let commands = ok(
            "start MQ102; STOP mq102 ;setstage MQ102 10; showobjective MQ102 5;\
             completeobjective MQ102 5; dump out dir/state.json",
        );

        assert_eq!(
            commands,
            [
                DebugQuestCommand::Start("MQ102".into()),
                DebugQuestCommand::Stop("mq102".into()),
                DebugQuestCommand::SetStage {
                    quest: "MQ102".into(),
                    stage: 10
                },
                DebugQuestCommand::ShowObjective {
                    quest: "MQ102".into(),
                    objective: 5
                },
                DebugQuestCommand::CompleteObjective {
                    quest: "MQ102".into(),
                    objective: 5
                },
                DebugQuestCommand::Dump(PathBuf::from("out dir/state.json")),
            ]
        );
    }

    #[test]
    fn an_empty_script_and_empty_segments_hold_no_command() {
        assert_eq!(ok(""), []);
        assert_eq!(ok(" ; ;; "), []);
    }

    #[test]
    fn a_bad_command_is_an_error_in_its_place_and_the_others_still_parse() {
        let parsed = parse_debug_script("start A; frobnicate A; setstage A ten; stop B");

        assert_eq!(parsed.len(), 4);
        assert_eq!(parsed[0], Ok(DebugQuestCommand::Start("A".into())));
        assert_eq!(
            parsed[1],
            Err(DebugCommandError::UnknownCommand("frobnicate".into()))
        );
        assert_eq!(
            parsed[2],
            Err(DebugCommandError::NotANumber {
                command: "setstage",
                value: "ten".into()
            })
        );
        assert_eq!(parsed[3], Ok(DebugQuestCommand::Stop("B".into())));
    }

    #[test]
    fn missing_and_extra_arguments_are_refused() {
        let error = |script: &str| parse_debug_script(script).remove(0).unwrap_err();

        assert_eq!(
            error("start"),
            DebugCommandError::MissingArgument {
                command: "start",
                expected: "<quest>"
            }
        );
        assert_eq!(
            error("setstage A"),
            DebugCommandError::MissingArgument {
                command: "setstage",
                expected: "<quest> <stage>"
            }
        );
        assert_eq!(
            error("dump"),
            DebugCommandError::MissingArgument {
                command: "dump",
                expected: "<path>"
            }
        );
        assert_eq!(
            error("start A B"),
            DebugCommandError::ExtraArgument {
                command: "start",
                extra: "B".into()
            }
        );
        assert_eq!(
            error("setstage A 1 2"),
            DebugCommandError::ExtraArgument {
                command: "setstage",
                extra: "2".into()
            }
        );
    }

    #[test]
    fn a_story_event_parses_its_code_and_every_member() {
        assert_eq!(
            ok(
                "StoryEvent cloc L1=000A01:T.esm l2=000A02:T.esm R1=000014:T.esm K1=000B01:T.esm \
                F1=weap/000C01:T.esm V1=-3 V2=4"
            ),
            [DebugQuestCommand::StoryEvent(DebugStoryEvent {
                code: *b"CLOC",
                k1: Some("000B01:T.esm".into()),
                l1: Some("000A01:T.esm".into()),
                l2: Some("000A02:T.esm".into()),
                r1: Some("000014:T.esm".into()),
                r2: None,
                f1: Some(FormRef {
                    key: "000C01:T.esm".into(),
                    record: *b"WEAP",
                }),
                v1: Some(-3),
                v2: Some(4),
            })]
        );
    }

    #[test]
    fn a_story_event_without_members_parses() {
        assert_eq!(
            ok("storyevent AIPL"),
            [DebugQuestCommand::StoryEvent(DebugStoryEvent {
                code: *b"AIPL",
                ..DebugStoryEvent::default()
            })]
        );
    }

    #[test]
    fn a_bad_story_event_names_what_is_wrong() {
        let error = |script: &str| parse_debug_script(script).remove(0).unwrap_err();

        assert_eq!(
            error("storyevent"),
            DebugCommandError::MissingArgument {
                command: "storyevent",
                expected: "<CODE> [<member>=<value>...]"
            }
        );
        assert_eq!(
            error("storyevent CLO"),
            DebugCommandError::BadEventCode("CLO".into())
        );
        assert_eq!(
            error("storyevent CL0C"),
            DebugCommandError::BadEventCode("CL0C".into())
        );
        assert_eq!(
            error("storyevent CLOC L1"),
            DebugCommandError::BadMember("L1".into())
        );
        assert_eq!(
            error("storyevent CLOC X9=1"),
            DebugCommandError::UnknownMember("X9".into())
        );
        assert_eq!(
            error("storyevent CLOC L1=A L1=B"),
            DebugCommandError::DuplicateMember("L1".into())
        );
        assert_eq!(
            error("storyevent AIPL F1=000C01:T.esm"),
            DebugCommandError::BadForm("000C01:T.esm".into())
        );
        assert_eq!(
            error("storyevent AIPL V1=many"),
            DebugCommandError::NotANumber {
                command: "storyevent",
                value: "many".into()
            }
        );
    }

    #[test]
    fn a_negative_number_parses_and_is_left_to_the_quest_operation_to_refuse() {
        assert_eq!(
            ok("showobjective A -1"),
            [DebugQuestCommand::ShowObjective {
                quest: "A".into(),
                objective: -1
            }]
        );
    }

    #[test]
    fn the_quest_end_commands_and_setactive_parse_with_their_arguments() {
        assert_eq!(
            ok("failobjective MQ102 3; completequest MQ102; failquest MQ102; setactive MQ102"),
            [
                DebugQuestCommand::FailObjective {
                    quest: "MQ102".into(),
                    objective: 3
                },
                DebugQuestCommand::CompleteQuest("MQ102".into()),
                DebugQuestCommand::FailQuest("MQ102".into()),
                DebugQuestCommand::SetActive("MQ102".into()),
            ]
        );
        assert_eq!(
            parse_debug_script("failquest").remove(0),
            Err(DebugCommandError::MissingArgument {
                command: "failquest",
                expected: "<quest>"
            })
        );
    }

    #[test]
    fn a_wait_takes_whole_and_fractional_seconds() {
        assert_eq!(
            ok("wait 3; WAIT 0.5; wait 0"),
            [
                DebugQuestCommand::Wait(Duration::from_secs(3)),
                DebugQuestCommand::Wait(Duration::from_millis(500)),
                DebugQuestCommand::Wait(Duration::ZERO),
            ]
        );
    }

    #[test]
    fn a_wait_without_a_usable_number_of_seconds_is_refused() {
        let error = |script: &str| parse_debug_script(script).remove(0).unwrap_err();

        assert_eq!(
            error("wait"),
            DebugCommandError::MissingArgument {
                command: "wait",
                expected: "<seconds>"
            }
        );
        for bad in ["soon", "-1", "NaN", "inf", "1 2"] {
            assert_eq!(
                error(&format!("wait {bad}")),
                DebugCommandError::BadWait(bad.into()),
                "{bad}"
            );
        }
    }
}
