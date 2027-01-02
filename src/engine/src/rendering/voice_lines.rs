use std::collections::HashSet;

use glam::Vec3;

use super::script_link::line_waits::{LineFrame, LineWaits};
use crate::assets::db::voice_files::{VoiceFileError, VoiceLineData};
use crate::audio::{
    AudioBackend, AudioSystem, FileSoundRequest, FileTiming, LazySoundResolver, SoundResolveError,
};
use crate::game_flow::Phase;
use crate::sim::scenes::{LineSource, VoiceLineRequest};

const LOG_TARGET: &str = "openfo4::voice_lines";

pub(in crate::rendering) type LineFailureLog = HashSet<(String, u8)>;

#[derive(Debug)]
pub(in crate::rendering) struct StartedLine {
    pub(in crate::rendering) instance: Option<u64>,
    pub(in crate::rendering) duration: Option<f32>,
    pub(in crate::rendering) pauses_in_menus: bool,
}

#[derive(Debug, thiserror::Error)]
pub(in crate::rendering) enum LineFailure {
    #[error("voice data is not loaded")]
    NoVoiceData,
    #[error("listener-sourced lines are not supported")]
    Listener,
    #[error(transparent)]
    VoiceFile(#[from] VoiceFileError),
    #[error("no timing data is loaded")]
    NoTimingData,
    #[error("cannot time the file without an audio device: {0}")]
    Timing(#[from] SoundResolveError),
    #[error("audio did not start the file")]
    NotStarted,
}

#[derive(Debug, PartialEq)]
pub(in crate::rendering) struct LinePlan {
    file_key: String,
    output_model: String,
    category: String,
    source: Option<Vec3>,
}

fn plan_line(
    data: &VoiceLineData,
    request: &VoiceLineRequest,
    position: [f32; 3],
) -> Result<LinePlan, VoiceFileError> {
    let file_key =
        data.files
            .file_key(&request.info, &request.voice_type, request.response_number)?;
    Ok(LinePlan {
        file_key: file_key.to_owned(),
        output_model: request
            .output_model
            .clone()
            .unwrap_or_else(|| data.defaults.output_model_3d.clone()),
        category: request
            .category
            .clone()
            .unwrap_or_else(|| data.defaults.category.clone()),
        source: Some(Vec3::from_array(position)),
    })
}

fn start_playing<B: AudioBackend>(
    audio: &mut AudioSystem<B>,
    request: &VoiceLineRequest,
    plan: &LinePlan,
) -> Result<StartedLine, LineFailure> {
    let owner = format!("scene line {}:{}", request.info, request.response_number);
    let sound = FileSoundRequest {
        file_key: &plan.file_key,
        source: plan.source,
        output_model: &plan.output_model,
        category: &plan.category,
    };
    let started = audio
        .start_script_file(&owner, &sound)
        .ok_or(LineFailure::NotStarted)?;
    Ok(StartedLine {
        instance: Some(started.id),
        duration: started.length.seconds(),
        pauses_in_menus: started.pauses_in_menus,
    })
}

fn start_timed(
    timing: &mut LazySoundResolver,
    plan: &LinePlan,
) -> Result<StartedLine, LineFailure> {
    let FileTiming {
        length,
        pauses_in_menus,
    } = timing.timing_of_file(&plan.file_key, &plan.output_model, &plan.category)?;
    Ok(StartedLine {
        instance: None,
        duration: length.seconds(),
        pauses_in_menus,
    })
}

pub(in crate::rendering) fn audio_menu_open(phase: Phase, pipboy_open: bool) -> bool {
    phase.shows_menu() || pipboy_open
}

pub(in crate::rendering) fn line_frame(
    phase: Phase,
    released: bool,
    pipboy_open: bool,
    dt: f32,
) -> LineFrame {
    LineFrame {
        phase,
        released,
        menu_open: audio_menu_open(phase, pipboy_open),
        dt,
    }
}

fn plan_scene_line(
    data: &VoiceLineData,
    request: &VoiceLineRequest,
) -> Result<LinePlan, LineFailure> {
    let LineSource::Speaker(position) = request.source else {
        return Err(LineFailure::Listener);
    };
    Ok(plan_line(data, request, position)?)
}

fn log_line_failure(
    log: &mut LineFailureLog,
    request: &VoiceLineRequest,
    failure: &LineFailure,
    emit: &mut dyn FnMut(&str),
) {
    if matches!(failure, LineFailure::NotStarted) {
        return;
    }
    let response = request.response_number;
    let info = &request.info;
    if log.insert((info.to_ascii_uppercase(), response)) {
        emit(&format!(
            "scene line {response} of INFO {info} refused: {failure}"
        ));
    }
}

fn start_line<B: AudioBackend>(
    audio: Option<&mut AudioSystem<B>>,
    timing: Option<&mut LazySoundResolver>,
    data: Option<&VoiceLineData>,
    request: &VoiceLineRequest,
) -> Result<StartedLine, LineFailure> {
    let plan = plan_scene_line(data.ok_or(LineFailure::NoVoiceData)?, request)?;
    match audio {
        Some(audio) => start_playing(audio, request, &plan),
        None => start_timed(timing.ok_or(LineFailure::NoTimingData)?, &plan),
    }
}

fn stop_line_sound<B: AudioBackend>(audio: Option<&mut AudioSystem<B>>, id: u64) {
    if let Some(audio) = audio {
        audio.stop_script_sound(id);
    }
}

pub(in crate::rendering) fn drive_line_frame<B: AudioBackend>(
    lines: &mut LineWaits,
    frame: LineFrame,
    data: Option<&VoiceLineData>,
    mut audio: Option<&mut AudioSystem<B>>,
    mut timing: Option<&mut LazySoundResolver>,
    log: &mut LineFailureLog,
) {
    lines.observe_world(frame.phase.in_world());
    lines.advance(frame);
    let batch = lines.take_batch(frame);
    for id in batch.cuts {
        stop_line_sound(audio.as_deref_mut(), id);
    }
    for start in batch.starts {
        let result = start_line(
            audio.as_deref_mut(),
            timing.as_deref_mut(),
            data,
            &start.request,
        );
        if let Err(error) = &result {
            log_line_failure(log, &start.request, error, &mut |message| {
                tracing::error!(target: LOG_TARGET, "{message}");
            });
        }
        lines.finish_start(start.token, result);
    }
}

#[cfg(test)]
#[path = "voice_lines_tests.rs"]
pub(crate) mod tests;

#[cfg(test)]
#[path = "voice_lines_proof.rs"]
mod playback_proof;
