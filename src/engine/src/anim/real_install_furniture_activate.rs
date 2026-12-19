//! The annotations of the first-person furniture clips checked against a converted installation:
//! each fires once, in order, at the time the clip's data gives it when the engine's player plays
//! the clip. Run with
//! `OPENFO4_INSTALL_DIR=<install> cargo test --lib real_install_furniture -- --ignored --nocapture`.

use super::clip::Clip;
use super::player::{AnimPlayer, FiredMarker};
use super::real_install_self_animation::Install;

const FRAME_SECONDS: f32 = 1.0 / 60.0;
/// The converted clips state their times to the millisecond.
const DATA_PRECISION_SECONDS: f32 = 0.0005;
/// The clip lengths are given to the centisecond.
const LENGTH_PRECISION_SECONDS: f32 = 0.005;
const NORMAL_SPEED: f32 = 1.0;
const START_SECONDS: f32 = 0.0;

struct FurnitureClip {
    name: &'static str,
    length_seconds: f32,
    /// The annotations the furniture reacts to, in the order of their times in the data.
    annotations: &'static [(&'static str, f32)],
}

const PIPBOY_PICKUP: FurnitureClip = FurnitureClip {
    name: "Furniture/Pipboy/Activate",
    length_seconds: 19.33,
    annotations: &[
        ("Off", 1.667),
        ("idleChairGetUp", 18.333),
        ("pipboyIdleRoot", 18.367),
    ],
};

const VAULT_CONSOLE: FurnitureClip = FurnitureClip {
    name: "Furniture/VaultConsole/Activate",
    length_seconds: 11.0,
    annotations: &[("On", 2.633), ("Off", 7.033), ("Play01", 8.900)],
};

/// One annotation as the player fired it: the frame that fired it ended at `frame_end`.
struct Firing {
    text: String,
    time: f32,
    frame_end: f32,
}

struct Playback {
    firings: Vec<Firing>,
    /// The player's time just before the frame in which a play ended or a looped clip wrapped.
    wrapped_after: Option<f32>,
}

fn play_through(clip: &Clip) -> Playback {
    let mut player = AnimPlayer::new(0, START_SECONDS, NORMAL_SPEED);
    let frame_limit = (clip.duration() / FRAME_SECONDS).ceil() as usize + 2;
    let mut firings = Vec::new();
    let mut wrapped_after = None;
    let mut fired: Vec<FiredMarker> = Vec::new();
    for _ in 0..frame_limit {
        let before = player.time();
        fired.clear();
        player.advance(FRAME_SECONDS, clip, &mut fired);
        firings.extend(fired.iter().map(|marker| Firing {
            text: clip.markers()[marker.marker_index].text.clone(),
            time: marker.time,
            frame_end: player.time(),
        }));
        if player.is_finished() || player.time() < before {
            wrapped_after = Some(before);
            break;
        }
    }
    Playback {
        firings,
        wrapped_after,
    }
}

fn assert_plays_as_the_data_says(furniture: &FurnitureClip) {
    let install = Install::open();
    let clip = install
        .clip(furniture.name)
        .unwrap_or_else(|error| panic!("{}: {error}", furniture.name));
    assert!(
        (clip.duration() - furniture.length_seconds).abs() <= LENGTH_PRECISION_SECONDS,
        "{}: length {} s, data {} s",
        furniture.name,
        clip.duration(),
        furniture.length_seconds
    );

    let playback = play_through(&clip);
    let observed: Vec<_> = playback
        .firings
        .iter()
        .map(|firing| (firing.text.as_str(), firing.time, firing.frame_end))
        .collect();
    eprintln!(
        "{}: {:?} length {} s, all annotations {:?}, end frame starts at {:?}",
        furniture.name,
        clip.cycle(),
        clip.duration(),
        observed,
        playback.wrapped_after
    );

    let named: Vec<&Firing> = playback
        .firings
        .iter()
        .filter(|firing| {
            furniture
                .annotations
                .iter()
                .any(|(text, _)| *text == firing.text)
        })
        .collect();
    assert_eq!(
        named.len(),
        furniture.annotations.len(),
        "{}: each named annotation fires exactly once: {observed:?}",
        furniture.name
    );
    for (firing, (text, data_time)) in named.iter().zip(furniture.annotations) {
        assert_eq!(
            firing.text, *text,
            "{}: order: {observed:?}",
            furniture.name
        );
        assert!(
            (firing.time - data_time).abs() <= DATA_PRECISION_SECONDS,
            "{}: {text} sits at {} s, data {data_time} s",
            furniture.name,
            firing.time
        );
        let late = firing.frame_end - data_time;
        assert!(
            (-DATA_PRECISION_SECONDS..=FRAME_SECONDS + DATA_PRECISION_SECONDS).contains(&late),
            "{}: {text} fires in the frame ending {late} s after its time {data_time} s",
            furniture.name
        );
    }

    let end_frame_starts = playback
        .wrapped_after
        .unwrap_or_else(|| panic!("{}: the play never ended or wrapped", furniture.name));
    let to_end = clip.duration() - end_frame_starts;
    assert!(
        (0.0..=FRAME_SECONDS).contains(&to_end),
        "{}: the play ends in the frame starting {to_end} s before the clip length {} s",
        furniture.name,
        clip.duration()
    );
}

#[test]
#[ignore = "needs the converted first-person clips in the install"]
fn the_pipboy_pickup_clip_fires_its_annotations_at_the_times_in_the_data() {
    assert_plays_as_the_data_says(&PIPBOY_PICKUP);
}

#[test]
#[ignore = "needs the converted first-person clips in the install"]
fn the_vault_console_clip_fires_its_annotations_at_the_times_in_the_data() {
    assert_plays_as_the_data_says(&VAULT_CONSOLE);
}
