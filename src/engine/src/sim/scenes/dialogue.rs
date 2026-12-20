//! What a Dialogue action says: the INFO of its topic that plays now, and the line requests of
//! that INFO's responses for the speaker at hand.

use std::collections::HashSet;

use super::lines::{LineSource, VoiceLineRequest};
use super::world::{SceneActor, SceneWorld};
use crate::assets::db::scenes::{DialogueAction, TopicInfo, VoiceDefaults};
use crate::random::RandomSource;
use crate::sim::pipboy::Sex;

/// `SOMDialoguePlayer2D`: the output model of the player's lines in first person, the only camera
/// the engine has (script audio's line contract).
pub(super) const PLAYER_OUTPUT_MODEL: &str = "087E40:Fallout4.esm";
/// `AudioCategoryVOCPlayer` (script audio's line contract).
pub(super) const PLAYER_CATEGORY: &str = "0B0EA4:Fallout4.esm";

/// Why an action has no line to play.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(super) enum Silence {
    #[error("no INFO of topic {0} can be said now")]
    NothingToSay(String),
    #[error("the speaker alias {0} holds no reference")]
    NoSpeaker(i32),
    #[error("INFO {info} names no speaker voice type for {speaker}")]
    NoVoiceType { info: String, speaker: String },
    #[error("the speaker {0} has no position")]
    NoPosition(String),
    #[error("the default object {0} names no player voice type")]
    NoPlayerVoice(&'static str),
    #[error("INFO {0} has no response")]
    NoResponse(String),
}

/// The first INFO in record order that is not said already and whose conditions hold; when it is
/// a random one, a uniform pick among it and the random INFOs after it up to the one that ends
/// the group, of those that also pass (PUBLIC: the Creation Kit's Random and Random End flags).
pub(super) fn pick_info<'a>(
    infos: &'a [TopicInfo],
    said: &HashSet<String>,
    passes: &mut dyn FnMut(&TopicInfo) -> bool,
    random: &mut dyn RandomSource,
) -> Option<&'a TopicInfo> {
    let sayable = |info: &TopicInfo| !(info.says_once() && said.contains(&info.form_key));
    let first = infos
        .iter()
        .position(|info| sayable(info) && passes(info))?;
    if !infos[first].is_random() {
        return Some(&infos[first]);
    }
    let mut group = vec![&infos[first]];
    if !infos[first].ends_random_group() {
        for info in infos[first + 1..]
            .iter()
            .take_while(|info| info.is_random())
        {
            if sayable(info) && passes(info) {
                group.push(info);
            }
            if info.ends_random_group() {
                break;
            }
        }
    }
    Some(group[random.below(group.len())])
}

/// One request per response, in response order.
pub(super) fn line_requests(
    info: &TopicInfo,
    action: &DialogueAction,
    alias_id: i32,
    quest: &str,
    world: &dyn SceneWorld,
    voices: &VoiceDefaults,
) -> Result<Vec<VoiceLineRequest>, Silence> {
    let actor = world
        .actor(quest, alias_id)
        .ok_or(Silence::NoSpeaker(alias_id))?;
    let (voice_type, source, default_model, category) = match actor {
        SceneActor::Player => (
            player_voice(voices, world.player_sex())?,
            LineSource::Listener,
            Some(PLAYER_OUTPUT_MODEL.to_owned()),
            Some(PLAYER_CATEGORY.to_owned()),
        ),
        SceneActor::Reference { key, position } => {
            let voice_type =
                info.speaker_voice_type
                    .clone()
                    .ok_or_else(|| Silence::NoVoiceType {
                        info: info.form_key.clone(),
                        speaker: key.clone(),
                    })?;
            let position = position.ok_or(Silence::NoPosition(key))?;
            (voice_type, LineSource::Speaker(position), None, None)
        }
    };
    let output_model = action
        .audio_output_override
        .clone()
        .or_else(|| info.output_override.clone())
        .or(default_model);
    if info.responses.is_empty() {
        return Err(Silence::NoResponse(info.form_key.clone()));
    }
    Ok(info
        .responses
        .iter()
        .map(|response| VoiceLineRequest {
            info: info.form_key.clone(),
            voice_type: voice_type.clone(),
            response_number: response.number,
            source,
            output_model: output_model.clone(),
            category: category.clone(),
        })
        .collect())
}

fn player_voice(voices: &VoiceDefaults, sex: Sex) -> Result<String, Silence> {
    let (voice, slot) = match sex {
        Sex::Male => (&voices.player_male_voice, "PVMA"),
        Sex::Female => (&voices.player_female_voice, "PVFA"),
    };
    voice.clone().ok_or(Silence::NoPlayerVoice(slot))
}
