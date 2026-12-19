//! The annotations of the first-person furniture clips checked against a converted installation:
//! each fires once, in order, at the time the clip's data gives it when the engine's player plays
//! the clip. Run with
//! `OPENFO4_INSTALL_DIR=<install> cargo test --lib real_install_furniture -- --ignored --nocapture`.

use super::behavior::AnnotationFilter;
use super::behavior::tests::{Graph, TestClips, instance};
use super::clip::{Clip, Cycle};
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
    /// Every annotation of the clip with its time in the data.
    annotations: &'static [(&'static str, f32)],
}

const PIPBOY_PICKUP: FurnitureClip = FurnitureClip {
    name: "Furniture/Pipboy/Activate",
    length_seconds: 19.33,
    annotations: &[
        ("CullBone.PipboyBone", 0.0),
        ("SoundPlay.NPCHumanPipboyClampOn", 0.0),
        ("pipboyClamp", 0.0),
        ("bAdjust1stPersonFOV_True", 0.0),
        ("PathTweenerEnd", 1.333),
        ("UncullBone.PipboyBone", 1.667),
        ("Off", 1.667),
        ("BootUp", 12.8),
        ("PipboyDustWipe", 13.967),
        ("idleChairSittingNoPerspectiveSwitch", 18.3),
        ("idleChairGetUp", 18.333),
        ("pipboyIdleRoot", 18.367),
    ],
};

const VAULT_CONSOLE: FurnitureClip = FurnitureClip {
    name: "Furniture/VaultConsole/Activate",
    length_seconds: 11.0,
    annotations: &[
        ("pipboyVaultConsole", 0.0),
        ("pipboyLightOff", 0.0),
        ("AnimObjLoad.AnimObjectPipboyPlug", 0.0),
        ("SoundPlay.NPCHumanPipboyDataCordVaultDoorA", 0.033),
        ("PathTweenerEnd", 0.567),
        ("pipboyLightOff", 1.233),
        ("AnimObjDraw.AnimObjectPipboyPlug", 1.4),
        ("On", 2.633),
        ("SoundPlay.NPCHumanPipboyDataCordVaultDoorB", 4.833),
        ("Off", 7.033),
        ("Soundplay.NPCHumanGearDoorPanelActivate", 7.667),
        ("pipboyLightOn", 7.833),
        ("Play01", 8.900),
    ],
};

/// One annotation as the player fired it: the frame that fired it ended at `frame_end`.
struct Firing {
    text: String,
    time: f32,
    frame_end: f32,
}

/// The firings of the first pass over the clip. The frame that wraps it keeps only the markers
/// from before the wrap: the ones after it belong to the second pass.
fn play_through(clip: &Clip) -> Vec<Firing> {
    let mut player = AnimPlayer::new(0, START_SECONDS, NORMAL_SPEED);
    let frame_limit = (clip.duration() / FRAME_SECONDS).ceil() as usize + 2;
    let mut firings = Vec::new();
    let mut fired: Vec<FiredMarker> = Vec::new();
    for _ in 0..frame_limit {
        let before = player.time();
        fired.clear();
        player.advance(FRAME_SECONDS, clip, &mut fired);
        let ended = player.is_finished() || player.time() < before;
        firings.extend(
            fired
                .iter()
                .filter(|marker| !ended || marker.time >= before)
                .map(|marker| Firing {
                    text: clip.markers()[marker.marker_index].text.clone(),
                    time: marker.time,
                    frame_end: player.time(),
                }),
        );
        if ended {
            break;
        }
    }
    firings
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

    let firings = play_through(&clip);
    let observed: Vec<_> = firings
        .iter()
        .map(|firing| (firing.text.as_str(), firing.time, firing.frame_end))
        .collect();

    assert_eq!(
        firings.len(),
        furniture.annotations.len(),
        "{}: every annotation fires exactly once: {observed:?}",
        furniture.name
    );
    assert!(
        firings.windows(2).all(|pair| pair[0].time <= pair[1].time),
        "{}: the annotations fire in time order: {observed:?}",
        furniture.name
    );
    for (text, data_time) in furniture.annotations {
        let matching: Vec<&Firing> = firings
            .iter()
            .filter(|firing| {
                firing.text == *text && (firing.time - data_time).abs() <= DATA_PRECISION_SECONDS
            })
            .collect();
        assert_eq!(
            matching.len(),
            1,
            "{}: {text} fires once at {data_time} s: {observed:?}",
            furniture.name
        );
        let late = matching[0].frame_end - data_time;
        assert!(
            (-DATA_PRECISION_SECONDS..=FRAME_SECONDS + DATA_PRECISION_SECONDS).contains(&late),
            "{}: {text} fires in the frame ending {late} s after its time {data_time} s",
            furniture.name
        );
    }

    assert_eq!(
        clip.cycle(),
        Cycle::Loop,
        "{}: the data says `cycle: loop`, so playing once must come from the behaviour graph's \
         `singlePlay` generator, never from the clip",
        furniture.name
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

/// The names the behavior graph raises while it plays the real pickup clip once, as the player's
/// animation hands them to the scripts: `raised_names` of every tick, with the clip time of the
/// tick. It starts at the clip's own time zero; the furniture slot of the player's graph, which
/// would start the clip from the furniture activation, is not part of this run.
fn names_raised_while_the_graph_plays(clip: Clip) -> Vec<(String, f32)> {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let root = graph.clip("Pickup", "Pickup.hkt", "singlePlay");
    let file = graph.file(root);
    let mut clips = TestClips::default().with("Pickup.hkt", clip);
    let mut instance = instance(&file, &mut clips);
    let mut raised = Vec::new();
    let frames = (PIPBOY_PICKUP.length_seconds / FRAME_SECONDS).ceil() as usize + 2;
    for frame in 1..=frames {
        let output = instance.tick(FRAME_SECONDS, &[], &[]).unwrap();
        let time = frame as f32 * FRAME_SECONDS;
        raised.extend(
            output
                .raised_names(instance.names(), AnnotationFilter::All)
                .map(|name| (name.to_owned(), time)),
        );
    }
    raised
}

#[test]
#[ignore = "needs the converted first-person clips in the install"]
fn the_names_the_graph_raises_while_the_pickup_clip_plays_include_pipboy_idle_root_at_its_time() {
    let install = Install::open();
    let clip = install.clip(PIPBOY_PICKUP.name).unwrap();
    let raised = names_raised_while_the_graph_plays((*clip).clone());
    let (_, expected) = PIPBOY_PICKUP
        .annotations
        .iter()
        .find(|(text, _)| *text == "pipboyIdleRoot")
        .unwrap();

    let times: Vec<f32> = raised
        .iter()
        .filter(|(name, _)| name == "pipboyIdleRoot")
        .map(|&(_, time)| time)
        .collect();
    assert_eq!(times.len(), 1, "pipboyIdleRoot is raised once: {raised:?}");
    let late = times[0] - expected;
    assert!(
        (-DATA_PRECISION_SECONDS..=FRAME_SECONDS + DATA_PRECISION_SECONDS).contains(&late),
        "pipboyIdleRoot raised at {} s, data {expected} s",
        times[0]
    );
}
