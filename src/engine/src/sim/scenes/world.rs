//! What the runner asks the world, and the `SimWorld` methods the script side reaches the scenes
//! through.

use super::lines::LinePlayer;
use super::runner::{SceneError, SceneRunner, SceneStep};
use crate::assets::db::conditions::Condition;
use crate::assets::db::quests::QuestCatalog;
use crate::sim::SimWorld;
use crate::sim::pipboy::Sex;
use crate::sim::quests::{AliasKey, PLAYER_REF, QuestKey, ScriptContext};
use crate::utils::warn_once;

#[derive(Debug, Clone, PartialEq)]
pub enum SceneActor {
    Player,
    Reference {
        key: String,
        /// Bethesda units; `None` when the data has no position.
        position: Option<[f32; 3]>,
    },
}

pub trait SceneWorld {
    fn quest_running(&self, quest: &str) -> bool;
    /// Conditions as the quest's own; one that cannot be answered counts as not holding, and the
    /// implementation logs it once per `owner`.
    fn conditions_hold(&self, quest: &str, conditions: &[Condition], owner: &str) -> bool;
    /// What the quest's alias holds; `None` when it holds nothing.
    fn actor(&self, quest: &str, alias_id: i32) -> Option<SceneActor>;
    fn player_sex(&self) -> Sex;
    /// Carries out the step and answers whether its quest still runs after it. A step of a quest
    /// that no longer runs is dropped, so a scene never restarts the quest it ended.
    fn apply(&mut self, step: SceneStep) -> bool;
}

/// The script side's part of a step the simulation has carried out.
pub type StepFollowUp<'a> = dyn FnMut(&mut SimWorld, &SceneStep) + 'a;

/// The simulation as the runner sees it, with the caller's script variables for the conditions and
/// the script side's follow-up of each step.
struct SimScenes<'a, 'f> {
    sim: &'a mut SimWorld,
    scripts: &'a ScriptContext<'a>,
    follow_up: &'a mut StepFollowUp<'f>,
}

impl SceneWorld for SimScenes<'_, '_> {
    fn quest_running(&self, quest: &str) -> bool {
        self.sim
            .quest_is_running(&QuestKey::new(quest))
            .unwrap_or_else(|error| {
                warn_once(&format!("scenes: quest {quest}"), || {
                    format!("scenes: a scene's quest {quest} counts as not running: {error}")
                });
                false
            })
    }

    fn conditions_hold(&self, quest: &str, conditions: &[Condition], owner: &str) -> bool {
        if conditions.is_empty() {
            return true;
        }
        let evaluation = match self.sim.quest_conditions_evaluation(
            &QuestKey::new(quest),
            conditions,
            self.scripts,
        ) {
            Ok(evaluation) => evaluation,
            Err(error) => {
                warn_once(&format!("scenes: conditions of {owner}"), || {
                    format!("scenes: the conditions of {owner} do not hold: {error}")
                });
                return false;
            }
        };
        if let Some(first) = evaluation.unanswered.first() {
            warn_once(&format!("scenes: unanswered {owner}"), || {
                format!(
                    "scenes: a condition of {owner} counts as not holding: function {}: {}",
                    first.function, first.error
                )
            });
        }
        evaluation.passed
    }

    fn actor(&self, quest: &str, alias_id: i32) -> Option<SceneActor> {
        let Ok(alias_id) = u32::try_from(alias_id) else {
            warn_once(&format!("scenes: alias {quest} {alias_id}"), || {
                format!(
                    "scenes: a scene of {quest} names the alias {alias_id}, which no alias can be"
                )
            });
            return None;
        };
        let alias = AliasKey::new(QuestKey::new(quest), alias_id);
        let reference = match self.sim.ref_alias_get_reference(&alias) {
            Ok(reference) => reference?,
            Err(error) => {
                warn_once(&format!("scenes: alias {alias}"), || {
                    format!("scenes: the scene actor {alias} cannot be read: {error}")
                });
                return None;
            }
        };
        let key = reference.key.as_str();
        if key == PLAYER_REF {
            return Some(SceneActor::Player);
        }
        let position = self
            .sim
            .world_facts
            .known_reference(key)
            .and_then(|placed| placed.position)
            .map(|position| position.map(|axis| axis as f32));
        Some(SceneActor::Reference {
            key: key.to_owned(),
            position,
        })
    }

    fn player_sex(&self) -> Sex {
        self.sim.player_sex()
    }

    fn apply(&mut self, step: SceneStep) -> bool {
        if !self.quest_running(step.quest()) {
            tracing::info!("scenes: {step:?} is dropped: its quest no longer runs");
            return false;
        }
        if let SceneStep::SetStage { quest, stage } = &step
            && let Err(error) = self.sim.quest_set_current_stage_id(
                &QuestKey::new(quest.as_str()),
                i32::from(*stage),
                self.scripts,
            )
        {
            tracing::warn!("scenes: a scene sets stage {stage} of {quest}: {error}");
        }
        (self.follow_up)(self.sim, &step);
        self.quest_running(step.quest())
    }
}

impl SimWorld {
    /// The one place the scenes read the player's sex from.
    fn player_sex(&self) -> Sex {
        self.pipboy.character.sex
    }

    pub fn scene_start(
        &mut self,
        scene: &str,
        scripts: &ScriptContext<'_>,
    ) -> Result<(), SceneError> {
        self.with_scenes(scripts, &mut |_, _| {}, |runner, catalog, world| {
            runner.start(&catalog.scenes, scene, world)
        })
    }

    pub fn scene_stop(&mut self, scene: &str) -> Result<(), SceneError> {
        let catalog = &self.quests.catalog().scenes;
        self.scenes.stop(catalog, scene)
    }

    pub fn scene_is_playing(&self, scene: &str) -> Result<bool, SceneError> {
        if self.quests.catalog().scenes.scene(scene).is_none() {
            return Err(SceneError::UnknownScene(scene.to_owned()));
        }
        Ok(self.scenes.is_playing(scene))
    }

    /// Moves the scenes on by `dt` game seconds. Each step is carried out as it happens, stages
    /// here and the rest by `follow_up`, before the runner goes on.
    pub fn advance_scenes(
        &mut self,
        dt: f32,
        scripts: &ScriptContext<'_>,
        lines: &mut dyn LinePlayer,
        follow_up: &mut StepFollowUp<'_>,
    ) {
        self.with_scenes(scripts, follow_up, |runner, catalog, world| {
            runner.advance(&catalog.scenes, dt, world, lines);
        });
    }

    /// Lends the runner out of `self`, so it can read and change the rest of the simulation
    /// while it moves.
    fn with_scenes<T>(
        &mut self,
        scripts: &ScriptContext<'_>,
        follow_up: &mut StepFollowUp<'_>,
        run: impl FnOnce(&mut SceneRunner, &QuestCatalog, &mut dyn SceneWorld) -> T,
    ) -> T {
        let mut runner = std::mem::take(&mut self.scenes);
        let catalog = self.quests.shared_catalog();
        let result = run(
            &mut runner,
            &catalog,
            &mut SimScenes {
                sim: self,
                scripts,
                follow_up,
            },
        );
        self.scenes = runner;
        result
    }
}
