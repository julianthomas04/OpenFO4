use std::path::PathBuf;

use glam::Vec3;

use super::{
    MockAudio, PeakReader, SAMPLE_RATE, SEED, mock_manager_settings, sine_flac, write_audio_file,
};
use crate::assets::db::animation_sounds::AnimationSoundCatalog;
use crate::assets::db::music::SoundCategory;
use crate::assets::db::sound_catalog::{
    DistanceAttenuation, STANDARD_DESCRIPTOR_TYPE, SoundDescriptor, SoundOutputModel,
};
use crate::assets::db::sound_file_loops::SoundFileLoops;
use crate::audio::{
    AudioFrame, AudioSystem, FileSoundRequest, LazySoundResolver, MenuMusicSettings,
};
use crate::game_flow::Phase;

pub const FILE: &str = "sound/generated/line.flac";
pub const OTHER_FILE: &str = "sound/generated/other.flac";
pub const DESCRIPTOR: &str = "generated-descriptor";
pub const MODEL: &str = "spatial-model";
pub const CATEGORY: &str = "mix-category";
pub const MODEL_DB: f32 = 3.0;
pub const CATEGORY_GAIN: f32 = 0.5;

pub fn catalog(pauses: bool) -> AnimationSoundCatalog {
    let mut catalog = AnimationSoundCatalog::default();
    catalog.sounds.output_models.insert(
        MODEL.into(),
        SoundOutputModel {
            form_key: MODEL.into(),
            editor_id: None,
            output_type: 0,
            static_attenuation_db: MODEL_DB,
            channels: vec![],
            distance_attenuation: DistanceAttenuation::Absent,
        },
    );
    catalog.sounds.categories.insert(
        CATEGORY.into(),
        SoundCategory {
            form_key: CATEGORY.into(),
            editor_id: None,
            parent: None,
            static_multiplier: Some(CATEGORY_GAIN),
            flags: if pauses { 0x08 } else { 0 },
        },
    );
    catalog
        .by_editor_id
        .insert(DESCRIPTOR.into(), DESCRIPTOR.into());
    catalog.sounds.descriptors.insert(
        DESCRIPTOR.into(),
        SoundDescriptor {
            form_key: DESCRIPTOR.into(),
            editor_id: Some(DESCRIPTOR.into()),
            descriptor_type: STANDARD_DESCRIPTOR_TYPE,
            base_descriptor: None,
            freq_shift_pct: 0,
            freq_variance_pct: 0,
            priority: 0,
            db_variance: 0,
            static_attenuation_centidb: 0,
            looping_flags: 0,
            category: Some(CATEGORY.into()),
            output_model: Some(MODEL.into()),
            sound_files: vec![FILE.into()],
            children: vec![],
            conditions: vec![],
        },
    );
    catalog
}

pub struct VoiceAudio {
    root: tempfile::TempDir,
}

impl Default for VoiceAudio {
    fn default() -> Self {
        Self::new()
    }
}

impl VoiceAudio {
    pub fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        write_audio_file(root.path(), FILE, &sine_flac(SAMPLE_RATE, SAMPLE_RATE));
        write_audio_file(
            root.path(),
            OTHER_FILE,
            &sine_flac(SAMPLE_RATE, SAMPLE_RATE / 2),
        );
        Self { root }
    }

    pub fn resolver(&self, pauses: bool) -> LazySoundResolver {
        LazySoundResolver::new(catalog(pauses), self.audio_dir(), SEED)
    }

    pub fn audio_dir(&self) -> PathBuf {
        self.root.path().join("audio")
    }

    pub fn system(&self, pauses: bool) -> (MockAudio, PeakReader) {
        let (settings, peak) = mock_manager_settings(SAMPLE_RATE);
        let mut audio = AudioSystem::new(
            settings,
            self.root.path(),
            MenuMusicSettings {
                enabled: false,
                file: FILE.into(),
                fade: std::time::Duration::ZERO,
                attenuation_millibels: 0,
            },
        )
        .unwrap();
        audio.set_sound_resolver(self.resolver(pauses));
        audio.set_sound_loops(SoundFileLoops::default());
        sync(&mut audio, false);
        (audio, peak)
    }
}

pub fn sync(audio: &mut MockAudio, menu_open: bool) {
    audio
        .sync(AudioFrame {
            listener: Some(Vec3::ZERO),
            menu_open,
            ..AudioFrame::from(Phase::InGame)
        })
        .unwrap();
}

pub fn request() -> FileSoundRequest<'static> {
    FileSoundRequest {
        file_key: FILE,
        source: None,
        output_model: MODEL,
        category: CATEGORY,
    }
}
