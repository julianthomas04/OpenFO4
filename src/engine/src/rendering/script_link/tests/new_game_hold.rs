//! Before the new game has begun, what the engine raises for scripts is held and delivered after
//! the begin; the game start's own stacks run on a clock of their own.

use super::quest_seam::{quest, with_stage};
use super::*;
use crate::assets::db::quests::Quest;
use crate::assets::db::scripts::QuestAttachment;
use crate::rendering::new_game::begin_when_ready;
use crate::rendering::script_link::QuestScripts;

const START_GAME_QUEST: &str = "0A0001:Test.esm";
const START_GAME_ENABLED: u32 = 0x1;
const START_GAME_STAGE: u16 = 50;

fn start_game_quest() -> Quest {
    let mut start_game = with_stage(quest(START_GAME_QUEST), START_GAME_STAGE);
    start_game.flags = START_GAME_ENABLED;
    start_game
}

fn quest_attachment(owner: &str, kind: &str, script: &str) -> QuestAttachment {
    QuestAttachment {
        owner: owner.to_owned(),
        kind: kind.to_owned(),
        alias_id: None,
        script: script.to_owned(),
        properties: Vec::new(),
    }
}

/// A closed link of these scripts, its quest system knowing the start-game quest and `quests`.
fn closed_link(scripts: Scripts, attachments: Vec<QuestAttachment>, quests: Vec<Quest>) -> Linked {
    let link = ScriptLink::new(
        scripts.source(),
        Box::new(ScriptedRandom::silent()),
        enables(),
        Duration::from_millis(1),
    )
    .with_quest_scripts(QuestScripts::from_attachments(attachments));
    let mut linked = closed(link);
    let mut installed = vec![start_game_quest()];
    installed.extend(quests);
    super::quest_seam::install(&mut linked.sim, installed);
    linked.sim.set_quest_script_events(true);
    linked
}

fn begin(link: &mut Linked) {
    let mut pending = true;
    begin_when_ready(
        &mut pending,
        &mut link.link,
        link.vm.as_ref(),
        &mut link.sim,
    );
    assert!(!pending, "the new game did not begin");
}

mod gate {
    use super::*;
    use crate::rendering::script_link::new_game_gate::GateError;

    /// The start-game quest with a script that does nothing, not attached yet.
    fn start_game_link() -> Linked {
        closed_link(
            base_types().add(script("StartScript").parent("Quest")),
            vec![quest_attachment(START_GAME_QUEST, "quest", "StartScript")],
            Vec::new(),
        )
    }

    #[test]
    fn the_scripts_are_released_once_the_begins_events_are_translated_and_stay_released() {
        let mut link = start_game_link();
        assert!(!link.is_released(), "released at construction");
        run(&mut link);
        assert!(link.quests_ready());
        assert!(!link.is_released(), "released before the begin");

        begin(&mut link);
        let at_the_begin = link.is_released();
        run(&mut link);
        let later: Vec<bool> = (0..5)
            .map(|_| {
                run(&mut link);
                link.is_released()
            })
            .collect();

        assert!(
            !at_the_begin,
            "released before the begin's events were translated"
        );
        assert_eq!(later, [true; 5]);
    }

    #[test]
    fn scripts_off_are_released_from_construction() {
        let mut off = ScriptLink::off(EnableOverlay::default());

        assert!(off.is_released());
        assert_eq!(off.new_game_began(), Ok(()));
        assert!(off.is_released());
    }

    #[test]
    fn a_begin_before_the_quests_are_ready_or_a_second_begin_is_an_error() {
        let mut link = start_game_link();

        let too_early = link.new_game_began();
        run(&mut link);
        let first = link.new_game_began();
        let second = link.new_game_began();

        assert_eq!(too_early, Err(GateError::BeganBeforeReady));
        assert_eq!(first, Ok(()));
        assert_eq!(second, Err(GateError::BeganTwice));
    }
}
