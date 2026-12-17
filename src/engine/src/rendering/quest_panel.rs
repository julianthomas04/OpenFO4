//! The developer menu's quest panel: the quests with their stage, run state and alias fills,
//! and buttons for the debug commands.

use crate::sim::quests::AliasContent;
use crate::sim::{DebugQuestCommand, QuestOverviewRow, SimWorld};

/// The most rows the panel lists at once.
const MAX_ROWS: usize = 40;

#[derive(Debug, Default)]
pub(super) struct QuestPanelState {
    filter: String,
    stage: i32,
    objective: i32,
    dump_path: String,
    /// The refusal of the last command, if it was refused.
    last_error: Option<String>,
}

impl QuestPanelState {
    /// Runs the commands the panel collected and keeps the last refusal for display.
    pub(super) fn run(&mut self, sim: &mut SimWorld, commands: Vec<DebugQuestCommand>) {
        for command in commands {
            match sim.run_quest_debug(&command) {
                Ok(()) => self.last_error = None,
                Err(error) => {
                    tracing::warn!("quests: debug command failed: {error}");
                    self.last_error = Some(error.to_string());
                }
            }
        }
    }
}

pub(super) fn quest_panel(
    ui: &mut egui::Ui,
    state: &mut QuestPanelState,
    sim: &SimWorld,
    commands: &mut Vec<DebugQuestCommand>,
) {
    ui.horizontal(|ui| {
        ui.label("Find:");
        ui.text_edit_singleline(&mut state.filter);
    });
    ui.horizontal(|ui| {
        ui.label("Stage:");
        ui.add(egui::DragValue::new(&mut state.stage));
        ui.label("Objective:");
        ui.add(egui::DragValue::new(&mut state.objective));
    });
    ui.horizontal(|ui| {
        ui.text_edit_singleline(&mut state.dump_path);
        let can_dump = !state.dump_path.trim().is_empty();
        if ui
            .add_enabled(can_dump, egui::Button::new("Dump state"))
            .clicked()
        {
            commands.push(DebugQuestCommand::Dump(state.dump_path.trim().into()));
        }
    });
    if let Some(error) = &state.last_error {
        ui.colored_label(ui.visuals().warn_fg_color, error);
    }
    let filter = state.filter.trim().to_ascii_lowercase();
    let mut shown = 0;
    for row in sim.quest_overview() {
        if !listed(&row, &filter) {
            continue;
        }
        if shown == MAX_ROWS {
            ui.label(format!(
                "more than {MAX_ROWS} quests match; narrow the search"
            ));
            break;
        }
        shown += 1;
        quest_row(ui, state, &row, commands);
    }
    if shown == 0 {
        ui.label("no quest has run; type part of an editor id or name to find one");
    }
}

/// A quest with progress is always listed; the others only when the search matches.
fn listed(row: &QuestOverviewRow<'_>, filter: &str) -> bool {
    if filter.is_empty() {
        return row.has_progress();
    }
    [row.quest.editor_id.as_deref(), row.quest.name.as_deref()]
        .into_iter()
        .flatten()
        .any(|text| text.to_ascii_lowercase().contains(filter))
        || row.quest.form_key.to_ascii_lowercase().contains(filter)
}

fn quest_row(
    ui: &mut egui::Ui,
    state: &QuestPanelState,
    row: &QuestOverviewRow<'_>,
    commands: &mut Vec<DebugQuestCommand>,
) {
    let QuestOverviewRow { quest, state: view } = row;
    let run_state = if view.running {
        "running"
    } else if view.completed {
        "completed"
    } else if view.failed {
        "failed"
    } else {
        "stopped"
    };
    let title = format!(
        "{} [{run_state}, stage {}]",
        quest.label(),
        view.current_stage
    );
    egui::CollapsingHeader::new(title)
        .id_salt(&quest.form_key)
        .show(ui, |ui| {
            let name = quest.form_key.clone();
            ui.label(format!(
                "{} | tracked: {}",
                quest.name.as_deref().unwrap_or("<no name>"),
                view.active
            ));
            ui.horizontal(|ui| {
                if ui.button("Start").clicked() {
                    commands.push(DebugQuestCommand::Start(name.clone()));
                }
                if ui.button("Stop").clicked() {
                    commands.push(DebugQuestCommand::Stop(name.clone()));
                }
                if ui.button("Set stage").clicked() {
                    commands.push(DebugQuestCommand::SetStage {
                        quest: name.clone(),
                        stage: state.stage,
                    });
                }
                if ui.button("Show objective").clicked() {
                    commands.push(DebugQuestCommand::ShowObjective {
                        quest: name.clone(),
                        objective: state.objective,
                    });
                }
                if ui.button("Complete objective").clicked() {
                    commands.push(DebugQuestCommand::CompleteObjective {
                        quest: name.clone(),
                        objective: state.objective,
                    });
                }
            });
            for (index, flags) in view.objectives {
                ui.label(format!(
                    "objective {index}: displayed {}, completed {}, failed {}",
                    flags.displayed, flags.completed, flags.failed
                ));
            }
            for (alias_id, content) in &view.aliases {
                let alias_name = quest
                    .aliases
                    .get(alias_id)
                    .and_then(|alias| alias.name.as_deref())
                    .unwrap_or("");
                ui.label(format!(
                    "alias {alias_id} {alias_name}: {}",
                    describe(content)
                ));
            }
            for (alias_id, cause) in view.unfilled_optional {
                ui.label(format!("alias {alias_id} empty: {cause}"));
            }
        });
}

fn describe(content: &AliasContent) -> String {
    match content {
        AliasContent::Ref(reference) => {
            format!("{} ({:?})", reference.key.as_str(), reference.script_type)
        }
        AliasContent::Location(location) => format!("location {}", location.as_str()),
        AliasContent::Collection(references) => {
            let keys: Vec<&str> = references.iter().map(|r| r.key.as_str()).collect();
            format!("{} references: {}", keys.len(), keys.join(", "))
        }
    }
}
