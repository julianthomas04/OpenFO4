//! `AudioSystem::play_hud_event` against a catalog that names the descriptors of the HUD events.

use crate::audio::HudSoundEvent;
use crate::audio::hud_rig::{peak_over, rig};
use crate::audio::test_support::SharedBuffer;
use crate::audio::test_support::footsteps::STONE_FILE;

#[test]
fn every_event_plays_the_sound_of_its_descriptor() {
    for event in [
        HudSoundEvent::QuestStarted,
        HudSoundEvent::QuestUpdated,
        HudSoundEvent::LocationDiscovered,
    ] {
        let mut rig = rig(&[event.descriptor()]);

        rig.audio.play_hud_event(event);

        assert!(peak_over(&mut rig) > 0.0, "{event:?} ({STONE_FILE})");
    }
}

#[test]
fn an_event_whose_descriptor_is_missing_logs_once_and_does_not_fail() {
    let mut rig = rig(&["UIQuestUpdate"]);
    let log = SharedBuffer::default();
    let _guard = log.capture("openfo4=error");

    for _ in 0..3 {
        rig.audio.play_hud_event(HudSoundEvent::QuestStarted);
    }

    let logged = log.drain();
    assert_eq!(logged.lines().count(), 1, "{logged}");
    assert!(logged.contains("UIQuestNew"), "{logged}");
    assert_eq!(peak_over(&mut rig), 0.0);
}
