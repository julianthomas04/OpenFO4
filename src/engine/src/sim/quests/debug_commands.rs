//! The debug switches for quests: a small command list (the `OPENFO4_QUESTS` switch and the
//! developer menu run it), and a JSON dump of the quest state.

use std::path::PathBuf;

use serde_json::{Value, json};

use super::commands::QuestCommand;
use super::keys::QuestKey;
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
    /// Writes the state of every quest that has any as JSON.
    Dump(PathBuf),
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
        "dump" if arguments.is_empty() => Err(DebugCommandError::MissingArgument {
            command: "dump",
            expected: "<path>",
        }),
        // The rest of the command is the path, so it may hold spaces but no `;`.
        "dump" => Ok(DebugQuestCommand::Dump(PathBuf::from(arguments))),
        _ => Err(DebugCommandError::UnknownCommand(verb.to_owned())),
    }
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
            DebugQuestCommand::Dump(path) => return self.write_quest_dump(path),
        };
        self.try_apply_quest(&quest_command)
            .map_err(DebugCommandError::Refused)
    }

    fn debug_quest(&self, name: &str) -> Result<QuestKey, DebugCommandError> {
        self.quest_key_by_editor_id(name)
            .or_else(|| {
                let quest = self.quests.catalog().quest(name)?;
                Some(QuestKey::new(quest.form_key.as_str()))
            })
            .ok_or_else(|| DebugCommandError::UnknownQuest(name.to_owned()))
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
    fn a_negative_number_parses_and_is_left_to_the_quest_operation_to_refuse() {
        assert_eq!(
            ok("showobjective A -1"),
            [DebugQuestCommand::ShowObjective {
                quest: "A".into(),
                objective: -1
            }]
        );
    }
}
