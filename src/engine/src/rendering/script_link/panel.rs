//! The "Scripts" section of the developer menu.

use super::ScriptLink;

pub(in crate::rendering) fn scripts_section(ui: &mut egui::Ui, link: &ScriptLink) {
    egui::CollapsingHeader::new("Scripts")
        .default_open(false)
        .show(ui, |ui| {
            let Some(stats) = link.stats() else {
                ui.label("Scripts off: the install has no script data");
                return;
            };
            let world = link.world_counts();
            ui.label(format!(
                "Budget: {:.2} ms per frame",
                link.budget().as_secs_f64() * 1000.0
            ));
            ui.label(format!("Instances: {}", stats.instances));
            ui.label(format!("Live stacks: {}", stats.stacks_alive));
            ui.label(format!("Instructions run: {}", stats.instructions_executed));
            egui::CollapsingHeader::new(format!("Errors: {}", stats.errors))
                .default_open(false)
                .show(ui, |ui| {
                    for (kind, count) in &stats.errors_by_kind {
                        ui.label(format!("{count}  {kind}"));
                    }
                });
            ui.label(format!(
                "References: {} known, {} in drawn cells, {} with scripts",
                world.known, world.loaded, world.attached
            ));
            ui.label(format!(
                "Blocked: {}, destroyed: {}, enable changes: {}",
                world.blocked, world.destroyed, world.enable_changes
            ));
            let calls: u64 = stats.unbound_natives.values().sum();
            egui::CollapsingHeader::new(format!(
                "Unbound natives: {} functions, {calls} calls",
                stats.unbound_natives.len()
            ))
            .default_open(false)
            .show(ui, |ui| {
                for (name, count) in &stats.unbound_natives {
                    ui.label(format!("{name}: {count}"));
                }
            });
        });
}
