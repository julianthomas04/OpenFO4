//! `stages` of `OPENFO4_DIAG`: one line per committed stage.

use crate::diag::Channel;
use crate::diag::DiagnosticsConfig;
use crate::diag::test_support::{infos, only, with_config};
use crate::sim::quests::test_support::*;

#[test]
fn a_committed_stage_logs_quest_stage_and_source() {
    let _guard = with_config(only(Channel::Stages));
    let mut harness = Harness::plain(vec![with_stage(quest(Q1, 0), 10, 0, vec![])]);
    harness.start(Q1).unwrap();

    let logged = infos(|| {
        harness.set_stage(Q1, 10).unwrap();
    });

    assert_eq!(logged, ["stage: quest=000801:Test.esm stage=10 source=Set"]);
}

#[test]
fn a_skipped_repeat_logs_no_stage_line() {
    let _guard = with_config(only(Channel::Stages));
    let mut harness = Harness::plain(vec![with_stage(quest(Q1, 0), 5, SHUTDOWN, vec![])]);
    harness.start(Q1).unwrap();
    let first = infos(|| {
        harness.set_stage(Q1, 5).unwrap();
    });
    assert!(harness.state(Q1).stages_done.contains(&5));

    let second = infos(|| {
        harness.stop(Q1);
    });

    assert_eq!(first, ["stage: quest=000801:Test.esm stage=5 source=Set"]);
    assert_eq!(second, Vec::<String>::new());
}

#[test]
fn with_the_channel_off_no_stage_line() {
    let _guard = with_config(DiagnosticsConfig::default());
    let mut harness = Harness::plain(vec![with_stage(quest(Q1, 0), 10, 0, vec![])]);
    harness.start(Q1).unwrap();

    let logged = infos(|| {
        harness.set_stage(Q1, 10).unwrap();
    });

    assert_eq!(logged, Vec::<String>::new());
}
