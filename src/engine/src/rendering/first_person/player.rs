//! The player's first-person body, posed every frame from the sim's player animation.

use std::path::Path;

use crate::anim::actor::first_person::load_first_person_animation;
use crate::anim::skeleton::Trs;
use crate::assets::db::DbClient;
use crate::rendering::first_person::body::{BodyView, FirstPersonBody};
use crate::rendering::skinning::CharacterSystem;
use crate::rendering::skinning::materials::CharacterGpuContext;
use crate::sim::SimWorld;
use crate::sim::player_anim::{PlayerAnimation, weapon_keywords};
use crate::startup::StartupError;
use crate::utils::error_once;

/// Log target of the player's animation events until audio and the weapon consume them.
const ANIMATION_EVENT_TARGET: &str = "openfo4::player_animation";

pub struct FirstPersonPlayer {
    body: FirstPersonBody,
    pose: Vec<Trs>,
}

impl FirstPersonPlayer {
    /// Starts the player's animation in `sim` and loads the body it poses, wearing
    /// `outfit` (paths relative to `asset_root`).
    pub fn boot(
        asset_root: &str,
        db: &DbClient,
        outfit: &[&str],
        sim: &mut SimWorld,
        gpu: &mut CharacterGpuContext,
    ) -> Result<Self, StartupError> {
        let animation = load_first_person_animation(asset_root, db)?;
        let items = db.get_items().map_err(StartupError::WeaponKeywords)?;
        sim.install_player_animation(Box::new(PlayerAnimation::new(
            animation.animator,
            weapon_keywords(&items),
        )));
        let body_paths: Vec<String> = outfit
            .iter()
            .map(|path| {
                Path::new(asset_root)
                    .join(path)
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        let body = FirstPersonBody::load(gpu, &animation.skeleton_path, &body_paths)?;
        Ok(Self {
            body,
            pose: Vec::new(),
        })
    }

    /// Poses the body for this frame from the sim's player pose, looking along `look` (yaw and
    /// pitch); hides it without a look (free camera) or without a placed player.
    pub fn sync(
        &mut self,
        characters: &mut CharacterSystem,
        sim: &mut SimWorld,
        look: Option<(f32, f32)>,
    ) {
        for event in sim.drain_player_anim_events() {
            tracing::trace!(target: ANIMATION_EVENT_TARGET, "{event:?}");
        }
        let view = look
            .zip(sim.player_eye())
            .map(|((yaw, pitch), eye)| BodyView { eye, yaw, pitch });
        let (Some(view), Some(pose)) = (view, sim.player_pose(&mut self.pose)) else {
            self.body.hide(characters);
            return;
        };
        if let Err(error) = self.body.show(characters, pose, &view) {
            error_once(&format!("first-person-body:{error}"), || {
                format!("first-person body: {error}")
            });
            self.body.hide(characters);
        }
    }
}
