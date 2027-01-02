//! The scenes on the script side: each frame the line ends go to the runner, the runner moves on,
//! and each stage and phase fragment becomes work as the runner reaches it. A stage's own work is
//! queued before the runner goes on.

use std::collections::{HashMap, HashSet};

use super::line_waits::LineWaits;
use super::quest_scripts::attach_form;
use super::{Cause, ScriptLink, VmVariables, Work, identity};
use crate::assets::db::scripts::ScriptFragment;
use crate::papyrus::{Budget, HostForm, LOG_TARGET, ScriptVm};
use crate::sim::scenes::{PhaseEdge, SceneStep};
use crate::sim::{ScriptContext, SimWorld};

/// The `script_fragments.kind` of a scene phase's fragment function.
const SCENE_PHASE: &str = "scene_phase";
/// `script_fragments.flags` of a scene phase fragment.
const ON_START: i64 = 1;
const ON_END: i64 = 2;
const SCENE_TYPE: &str = "Scene";

#[derive(Debug, PartialEq, Eq)]
struct PhaseFragment {
    script: String,
    function: String,
}

/// The phase fragments by scene, phase and edge, the line port, and the scenes whose fragment
/// scripts are attached.
pub(super) struct SceneLink {
    fragments: HashMap<(String, usize, PhaseEdge), Vec<PhaseFragment>>,
    pub(super) lines: LineWaits,
    attached: HashSet<String>,
}

impl Default for SceneLink {
    fn default() -> Self {
        Self::from_rows(&[])
    }
}

impl SceneLink {
    pub(super) fn from_rows(rows: &[ScriptFragment]) -> Self {
        let mut fragments: HashMap<(String, usize, PhaseEdge), Vec<PhaseFragment>> = HashMap::new();
        for row in rows.iter().filter(|row| row.kind == SCENE_PHASE) {
            let phase = row
                .fragment_index
                .and_then(|index| usize::try_from(index).ok());
            let edges = [(ON_START, PhaseEdge::Start), (ON_END, PhaseEdge::End)]
                .into_iter()
                .filter(|(bit, _)| row.flags.is_some_and(|flags| flags & bit != 0))
                .map(|(_, edge)| edge);
            let Some(phase) = phase else {
                tracing::warn!(
                    target: LOG_TARGET,
                    "the scene fragment {} of {} names no phase and never runs",
                    row.function,
                    row.owner
                );
                continue;
            };
            let mut any = false;
            for edge in edges {
                any = true;
                fragments
                    .entry((row.owner.clone(), phase, edge))
                    .or_default()
                    .push(PhaseFragment {
                        script: row.script.clone(),
                        function: row.function.clone(),
                    });
            }
            if !any {
                tracing::warn!(
                    target: LOG_TARGET,
                    "the scene fragment {} of {} is neither a start nor an end fragment and never runs",
                    row.function,
                    row.owner
                );
            }
        }
        Self {
            fragments,
            lines: LineWaits::default(),
            attached: HashSet::new(),
        }
    }
}

impl ScriptLink {
    pub(in crate::rendering) fn line_waits_mut(&mut self) -> &mut LineWaits {
        &mut self.scenes.lines
    }

    /// Moves the scenes on by the frame's game time. Each stage a scene sets is carried out, and
    /// its quest work queued, before the scene goes on; each phase fragment is queued as it comes.
    pub(super) fn advance_scenes(
        &mut self,
        vm: &mut ScriptVm,
        dt: f32,
        budget: &mut dyn Budget,
        sim: &mut SimWorld,
    ) {
        let mut lines = std::mem::take(&mut self.scenes.lines);
        let mut first_fragments = Vec::new();
        {
            let variables = VmVariables(vm);
            let scripts = ScriptContext {
                variables: &variables,
            };
            let mut follow_up = |sim: &mut SimWorld, step: &SceneStep| match step {
                SceneStep::SetStage { .. } => {
                    self.queue_quest_events(budget, sim, usize::MAX);
                }
                SceneStep::Fragment {
                    scene, phase, edge, ..
                } => {
                    if self.queue_phase_fragments(scene, *phase, *edge) {
                        first_fragments.push(scene.clone());
                    }
                }
            };
            sim.advance_scenes(dt, &scripts, &mut lines, &mut follow_up);
        }
        self.scenes.lines = lines;
        for scene in first_fragments {
            let form = HostForm {
                identity: identity(&scene),
                native_type: SCENE_TYPE.to_owned(),
            };
            attach_form(vm, sim, &form, self.quest_pass.scripts().of(&scene));
        }
    }

    /// Queues the scene's fragments of this phase edge; whether the scene's form is still to be
    /// attached, which happens before the queue runs.
    fn queue_phase_fragments(&mut self, scene: &str, phase: usize, edge: PhaseEdge) -> bool {
        let Some(fragments) = self.scenes.fragments.get(&(scene.to_owned(), phase, edge)) else {
            return false;
        };
        self.queue
            .extend(fragments.iter().map(|fragment| Work::Call {
                form: scene.to_owned(),
                script: fragment.script.clone(),
                function: fragment.function.clone(),
                args: Vec::new(),
                cause: Cause::Engine,
                stage_of: None,
            }));
        self.scenes.attached.insert(scene.to_owned())
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scene_receives_bridge_end() {
        use crate::audio::clock::AudioClock;
        use crate::audio::events::EventKind;
        use crate::audio::test_support::scene_voice::{FILE, OTHER_FILE, VoiceAudio};
        use crate::audio::test_support::{SAMPLE_RATE, memory_sink};
        use crate::papyrus::InstructionBudget;
        use crate::papyrus::test_vm::Scripts;
        use crate::random::test_support::ScriptedRandom;
        use crate::rendering::voice_lines::tests::{OPEN, SceneStory, data};
        use crate::rendering::voice_lines::{LineFailureLog, drive_line_frame};
        use crate::rendering::world_streamer::EnableOverlay;

        let fixture = VoiceAudio::new();
        let (mut audio, _) = fixture.system(false);
        let (sink, events) = memory_sink();
        let clock = AudioClock::started(SAMPLE_RATE);
        audio.set_event_sink(Box::new(sink), clock);
        let mut story = SceneStory::new();
        let mut link = ScriptLink::off(EnableOverlay::default());
        let mut vm = ScriptVm::new(
            Scripts::default().source(),
            Box::new(ScriptedRandom::silent()),
        );
        let mut budget = InstructionBudget::new(1_000);
        let data = data();
        let mut log = LineFailureLog::default();
        let mut frame = |story: &mut SceneStory| {
            link.advance_scenes(&mut vm, OPEN.dt, &mut budget, &mut story.sim);
            drive_line_frame(
                link.line_waits_mut(),
                OPEN,
                Some(&data),
                Some(&mut audio),
                None,
                &mut log,
            );
        };
        let started_files = || {
            events
                .events()
                .into_iter()
                .filter(|event| event.kind == EventKind::Play)
                .filter_map(|event| event.file_key)
                .collect::<Vec<_>>()
        };

        frame(&mut story);
        assert_eq!(started_files(), [FILE]);
        assert!(!story.next_phase_ran());
        frame(&mut story);
        assert_eq!(started_files(), [FILE]);
        frame(&mut story);
        assert_eq!(started_files(), [FILE, OTHER_FILE]);
        assert!(!story.next_phase_ran());
        frame(&mut story);
        frame(&mut story);

        assert!(story.next_phase_ran());
    }

    fn row(kind: &str, phase: Option<i64>, flags: Option<i64>, function: &str) -> ScriptFragment {
        ScriptFragment {
            owner: "S1".to_owned(),
            kind: kind.to_owned(),
            stage: None,
            stage_index: None,
            fragment_index: phase,
            flags,
            script: "SF_S1".to_owned(),
            function: function.to_owned(),
        }
    }

    fn functions(link: &SceneLink, phase: usize, edge: PhaseEdge) -> Vec<&str> {
        link.fragments
            .get(&("S1".to_owned(), phase, edge))
            .map_or_else(Vec::new, |fragments| {
                fragments.iter().map(|f| f.function.as_str()).collect()
            })
    }

    #[test]
    fn phase_fragments_are_kept_by_phase_and_by_the_edge_their_flags_name() {
        let link = SceneLink::from_rows(&[
            row("scene_phase", Some(0), Some(2), "Fragment_Phase_01_End"),
            row("scene_phase", Some(1), Some(1), "Fragment_Phase_02_Begin"),
            row("scene_phase", Some(1), Some(3), "Fragment_Phase_02_Both"),
            row("quest_stage", Some(0), Some(2), "Fragment_Stage_0000"),
            row("scene_phase", None, Some(2), "Fragment_Without_Phase"),
        ]);

        assert_eq!(
            functions(&link, 0, PhaseEdge::End),
            ["Fragment_Phase_01_End"]
        );
        assert_eq!(functions(&link, 0, PhaseEdge::Start), Vec::<&str>::new());
        assert_eq!(
            functions(&link, 1, PhaseEdge::Start),
            ["Fragment_Phase_02_Begin", "Fragment_Phase_02_Both"]
        );
        assert_eq!(
            functions(&link, 1, PhaseEdge::End),
            ["Fragment_Phase_02_Both"]
        );
    }
}
