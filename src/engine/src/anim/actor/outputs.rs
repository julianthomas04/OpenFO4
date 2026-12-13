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
    /// The draw of an equipped weapon is complete.
    EquipComplete,
    PipboyRaised,
    PipboyLowered,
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
            out.push(ActorEvent::Sound(sound.to_owned()));
        }
    }
    out.extend(
        graph_events
            .filter_map(|event| sound_of(bindings, event))
            .map(|sound| ActorEvent::Sound(sound.to_owned())),
    );
}

fn sound_of<'t>(bindings: &AnnotationBindings, text: &'t str) -> Option<&'t str> {
    bindings
        .sound_prefixes
        .iter()
        .find_map(|prefix| text.strip_prefix(prefix))
        .filter(|sound| !sound.is_empty())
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
