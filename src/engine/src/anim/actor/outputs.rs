use super::bindings::AnnotationBindings;
use crate::anim::behavior::Annotation;

/// A foot or jump mark of the playing animation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FootMark {
    Left,
    Right,
    SprintLeft,
    SprintRight,
    JumpUp,
    JumpDown,
}

/// Whether the actor has a weapon and where it is: the state the draw and sheathe commands
/// move between.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WeaponStance {
    NoWeapon,
    Holstered,
    Drawn,
}

/// What the actor's animation did this tick that the rest of the game reacts to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActorEvent {
    Foot(FootMark),
    /// A sound the animation plays, by the name the graph or clip gives it.
    Sound(String),
    /// The weapon reached the hand: from now on it is carried visibly.
    WeaponShown,
    /// The weapon left the hand.
    WeaponHidden,
    /// The graph starts drawing the equipped weapon: the moment its draw sound belongs to.
    DrawStarted,
    /// The weapon in hand starts to be holstered, or is taken from the hand behind the Pip-Boy.
    HolsterStarted,
    /// The draw of an equipped weapon is complete.
    EquipComplete,
    PipboyRaised,
    PipboyLowered,
    /// A Pip-Boy command was refused because furniture occupies the slot.
    PipboyCommandIgnored,
}

/// The foot marks and sounds of this tick's annotations and graph events. An annotation crossed by
/// several blended clips at once (synchronized cycles mark the same moment) counts once.
pub(super) fn translate<'e>(
    bindings: &AnnotationBindings,
    annotations: &[Annotation],
    graph_events: impl Iterator<Item = &'e str>,
    out: &mut Vec<ActorEvent>,
) {
    for (index, annotation) in annotations.iter().enumerate() {
        let text = annotation.text.as_str();
        if annotations[..index]
            .iter()
            .any(|earlier| earlier.text == text)
        {
            continue;
        }
        if let Some(&(_, mark)) = bindings.footsteps.iter().find(|(name, _)| *name == text) {
            out.push(ActorEvent::Foot(mark));
        } else if let Some(sound) = sound_of(bindings, text) {
            tracing::debug!(
                "annotation of clip {} asks for sound {sound}",
                annotation.clip
            );
            out.push(ActorEvent::Sound(sound.to_owned()));
        }
    }
    out.extend(
        graph_events
            .filter_map(|event| sound_of(bindings, event))
            .inspect(|sound| tracing::debug!("graph event asks for sound {sound}"))
            .map(|sound| ActorEvent::Sound(sound.to_owned())),
    );
}

/// The sound a play annotation names. The data spells the prefix both `SoundPlay.` and
/// `Soundplay.` and leaves a trailing space on a name, so the prefix matches ignoring case and the
/// name is trimmed; this assumes Bethesda annotation keywords are case-insensitive, which rests on
/// those two spellings of the same keyword in the first-person clips.
fn sound_of<'t>(bindings: &AnnotationBindings, text: &'t str) -> Option<&'t str> {
    bindings
        .sound_prefixes
        .iter()
        .find_map(|prefix| strip_prefix_ignoring_case(text, prefix))
        .map(str::trim)
        .filter(|sound| !sound.is_empty())
}

fn strip_prefix_ignoring_case<'t>(text: &'t str, prefix: &str) -> Option<&'t str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

#[cfg(test)]
mod tests {
    use super::*;

    const BINDINGS: AnnotationBindings = AnnotationBindings {
        footsteps: &[("StepL", FootMark::Left), ("StepR", FootMark::Right)],
        sound_prefixes: &["Play.", "Play:"],
    };

    fn annotation(text: &str, clip: &str) -> Annotation {
        Annotation {
            text: text.to_owned(),
            clip: clip.to_owned(),
            event: None,
        }
    }

    #[test]
    fn foot_marks_and_sounds_are_told_apart_and_the_rest_is_ignored() {
        let mut out = Vec::new();
        translate(
            &BINDINGS,
            &[
                annotation("StepL", "Walk"),
                annotation("Play.Swish", "Walk"),
                annotation("Unrelated", "Walk"),
                annotation("Play.", "Walk"),
            ],
            ["Play:Clank", "unrelatedEvent"].into_iter(),
            &mut out,
        );
        assert_eq!(
            out,
            [
                ActorEvent::Foot(FootMark::Left),
                ActorEvent::Sound("Swish".to_owned()),
                ActorEvent::Sound("Clank".to_owned()),
            ]
        );
    }

    #[test]
    fn a_sound_name_is_trimmed_and_its_prefix_may_be_in_any_case() {
        let mut out = Vec::new();
        translate(
            &BINDINGS,
            &[
                annotation("Play.Dial ", "Walk"),
                annotation("play.Door", "Walk"),
                annotation("PLAY:Hum", "Walk"),
                annotation("Pla", "Walk"),
                annotation("Play.  ", "Walk"),
            ],
            std::iter::empty(),
            &mut out,
        );
        assert_eq!(
            out,
            [
                ActorEvent::Sound("Dial".to_owned()),
                ActorEvent::Sound("Door".to_owned()),
                ActorEvent::Sound("Hum".to_owned()),
            ]
        );
    }

    #[test]
    fn a_mark_crossed_by_several_blended_clips_counts_once() {
        let mut out = Vec::new();
        translate(
            &BINDINGS,
            &[
                annotation("StepR", "Walk"),
                annotation("StepR", "Run"),
                annotation("StepL", "Run"),
            ],
            std::iter::empty(),
            &mut out,
        );
        assert_eq!(
            out,
            [
                ActorEvent::Foot(FootMark::Right),
                ActorEvent::Foot(FootMark::Left)
            ]
        );
    }
}
