//! The sounds of the events the HUD announces.
//!
//! The game's data holds no event to sound mapping: the default objects, the game settings, the
//! interface movies and the references to the sound descriptors were all checked and bind none of
//! these events. The table rests on vanilla recordings instead, each row on the offset of the
//! sound's onset from the first frame of its display event.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HudSoundEvent {
    QuestStarted,
    QuestUpdated,
    LocationDiscovered,
}

/// The scripts' name the sounds of HUD events are reported under.
pub(super) const HUD_SOUND_SOURCE: &str = "HUD";

/// The editor id of the sound descriptor each event plays.
const HUD_EVENT_SOUNDS: [(HudSoundEvent, &str); 3] = [
    // Recordings `qp_trigger_finale_v3` -0.091 s and `quest_hud_stacking` -0.046 s against the
    // start banner (`script-audio_p5-evidence.md`, facts table).
    (HudSoundEvent::QuestStarted, "UIQuestNew"),
    // The same recordings, -0.136 s and -0.104 s against the objective line.
    (HudSoundEvent::QuestUpdated, "UIQuestUpdate"),
    // `qp_trigger_finale_v3`, -0.083 s against the location banner.
    (HudSoundEvent::LocationDiscovered, "UIDiscoverLocation"),
];

impl HudSoundEvent {
    /// The editor id of the sound descriptor the event plays.
    pub fn descriptor(self) -> &'static str {
        HUD_EVENT_SOUNDS
            .iter()
            .find_map(|(event, descriptor)| (*event == self).then_some(*descriptor))
            .expect("every event has a row in the table")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EVENTS: [HudSoundEvent; 3] = [
        HudSoundEvent::QuestStarted,
        HudSoundEvent::QuestUpdated,
        HudSoundEvent::LocationDiscovered,
    ];

    #[test]
    fn each_event_has_its_descriptor() {
        let descriptors: Vec<&str> = EVENTS.iter().map(|event| event.descriptor()).collect();

        assert_eq!(
            descriptors,
            ["UIQuestNew", "UIQuestUpdate", "UIDiscoverLocation"]
        );
    }

    #[test]
    fn the_table_has_one_row_per_event() {
        assert_eq!(HUD_EVENT_SOUNDS.len(), EVENTS.len());
        assert!(EVENTS.iter().all(|event| {
            HUD_EVENT_SOUNDS
                .iter()
                .filter(|(row, _)| row == event)
                .count()
                == 1
        }));
    }
}
