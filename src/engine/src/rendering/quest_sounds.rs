//! The sounds the quest notices of a frame play: the new-quest and the quest-updated sounds of the
//! HUD, one per notice that announces it.

use crate::audio::HudSoundEvent;
use crate::sim::{QuestKey, QuestNotice};

/// The sound a notice plays, with the quest it announces. A started quest plays the new-quest sound
/// and a log entry shown plays the updated sound; completing, failing and the objective changes play
/// nothing of their own, and no notice announces a discovered location yet. ASSUMED: a stage logged
/// twice in one frame plays the sound twice, as vanilla's rule is not captured yet.
pub(super) fn sound_of(notice: &QuestNotice) -> Option<(&QuestKey, HudSoundEvent)> {
    match notice {
        QuestNotice::Started { quest } => Some((quest, HudSoundEvent::QuestStarted)),
        QuestNotice::LogUpdated { quest, .. } => Some((quest, HudSoundEvent::QuestUpdated)),
        QuestNotice::Completed { .. }
        | QuestNotice::Failed { .. }
        | QuestNotice::ObjectiveChanged { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::ObjectiveFlags;

    fn quest() -> QuestKey {
        QuestKey::new("0A:T.esm")
    }

    fn sounds_of(notices: &[QuestNotice]) -> Vec<HudSoundEvent> {
        notices
            .iter()
            .filter_map(sound_of)
            .map(|(_, event)| event)
            .collect()
    }

    fn log_updated() -> QuestNotice {
        QuestNotice::LogUpdated {
            quest: quest(),
            stage: 10,
            entry: 1,
        }
    }

    #[test]
    fn a_started_quest_plays_the_new_quest_sound_and_a_log_entry_the_updated_sound() {
        let notices = [QuestNotice::Started { quest: quest() }, log_updated()];

        let sounds = sounds_of(&notices);

        assert_eq!(
            sounds,
            [HudSoundEvent::QuestStarted, HudSoundEvent::QuestUpdated]
        );
    }

    #[test]
    fn completing_failing_and_objective_changes_play_nothing() {
        let notices = [
            QuestNotice::Completed { quest: quest() },
            QuestNotice::Failed { quest: quest() },
            QuestNotice::ObjectiveChanged {
                quest: quest(),
                objective: 1,
                state: ObjectiveFlags::default(),
                forced: false,
            },
        ];

        assert_eq!(sounds_of(&notices).len(), 0);
    }

    #[test]
    fn assumed_a_stage_logged_twice_in_one_frame_plays_the_updated_sound_twice() {
        let notices = [log_updated(), log_updated()];

        assert_eq!(sounds_of(&notices).len(), 2);
    }
}
