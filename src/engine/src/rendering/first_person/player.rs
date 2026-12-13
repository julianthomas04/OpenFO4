//! The player's first-person body, posed every frame from the sim's player animation.

use std::path::Path;

use egui::{Pos2, Rect, Vec2};
use glam::Mat4;

use crate::anim::actor::first_person::load_first_person_animation;
use crate::anim::skeleton::{Skeleton, Trs};
use crate::assets::db::DbClient;
use crate::rendering::first_person::attachment::RigidAttachment;
use crate::rendering::first_person::body::{
    BodyError, BodyView, CameraPose, FirstPersonBody, THIRD_PERSON_SKELETON,
};
use crate::rendering::pipboy::screen_mapping::{ProjectedScreen, ScreenSurface};
use crate::rendering::skinning::CharacterSystem;
use crate::rendering::skinning::materials::{CharacterGpuContext, NodeMaterial};
use crate::rendering::skinning::rig::{CreatureRig, ParsedAttachment, RigidAttachmentDef};
use crate::sim::SimWorld;
use crate::sim::player_anim::{PlayerAnimation, weapon_keywords};
use crate::startup::StartupError;
use crate::utils::error_once;

/// Log target of the player's animation events until audio and the weapon consume them.
const ANIMATION_EVENT_TARGET: &str = "openfo4::player_animation";

/// The Pip-Boy's model, relative to the asset root. The equipped Pip-Boy's armor addon names the
/// same model as its first-person mesh; it rides the wrist rigidly rather than as a skinned body.
pub(super) const PIPBOY_MODEL: &str = "meshes/Pipboy/CharacterAssets/Pipboy.glb";
/// The first-person skeleton's joint the Pip-Boy's root rides.
pub(super) const PIPBOY_JOINT: &str = "PipboyBone";
/// The Stealth Boy's screen overlay, shown in the original only while a Stealth Boy works.
pub(super) const PIPBOY_SKIPPED_NODES: [&str; 1] = ["ScreenStealthBoy"];
/// The Pip-Boy's screen surface, which shows the interface.
const PIPBOY_SCREEN_NODE: &str = "Screen:0";
/// The texture coordinates of the screen surface the Pip-Boy's frame leaves in sight, where the
/// interface is fitted. The model and its materials map the whole render target onto the surface
/// unscaled (no UV offset or scale in the shape or its material, and the original's target is the
/// shell's 876 x 700 stage), but the frame covers the surface's edges. Measured on `Pipboy.glb`:
/// along the screen's normal, texture coordinates 0.06 to 0.94 across and 0.06 to 0.93 down are
/// uncovered including the rounded corners; this keeps a margin of 0.01 against the slanted view.
const PIPBOY_GLASS_UV: Rect = Rect::from_min_max(Pos2::new(0.07, 0.07), Pos2::new(0.93, 0.92));

pub struct FirstPersonPlayer {
    body: FirstPersonBody,
    pipboy: RigidAttachment,
    /// The Pip-Boy's screen in the model's space, for pointing at it.
    pipboy_screen: ScreenSurface,
    pose: Vec<Trs>,
}

impl FirstPersonPlayer {
    /// Starts the player's animation in `sim` and loads the body it poses, wearing
    /// `outfit` (paths relative to `asset_root`), and the Pip-Boy on its wrist, whose screen draws
    /// with the material `screen_material`.
    pub fn boot(
        asset_root: &str,
        db: &DbClient,
        outfit: &[&str],
        sim: &mut SimWorld,
        gpu: &mut CharacterGpuContext,
        screen_material: u32,
    ) -> Result<Self, StartupError> {
        let animation = load_first_person_animation(asset_root, db)?;
        let items = db.get_items().map_err(StartupError::WeaponKeywords)?;
        sim.install_player_animation(Box::new(PlayerAnimation::new(
            animation.animator,
            weapon_keywords(&items),
        )));
        let body_paths: Vec<String> = outfit
            .iter()
            .map(|path| full_path(asset_root, path))
            .collect();
        let body = FirstPersonBody::load(
            gpu,
            &animation.skeleton_path,
            &full_path(asset_root, THIRD_PERSON_SKELETON),
            &body_paths,
        )?;
        let pipboy_path = full_path(asset_root, PIPBOY_MODEL);
        let def = RigidAttachmentDef {
            path: &pipboy_path,
            joint: PIPBOY_JOINT,
            skipped_nodes: &PIPBOY_SKIPPED_NODES,
            node_materials: &[NodeMaterial {
                node: PIPBOY_SCREEN_NODE,
                material_id: screen_material,
            }],
        };
        let (parsed, pipboy_screen) = parse_pipboy(&body.rig().skeleton, &def)?;
        let pipboy = RigidAttachment::from_parsed(body.rig(), &def, &parsed, gpu)
            .map_err(BodyError::Attachment)?;
        Ok(Self {
            body,
            pipboy,
            pipboy_screen,
            pose: Vec::new(),
        })
    }

    /// Poses the body for this frame from the sim's player pose, looking along `look` (yaw and
    /// pitch); hides it without a look (free camera) or without a placed player. While the
    /// Pip-Boy is anywhere but down, returns the view on the animated camera bone.
    pub fn sync(
        &mut self,
        characters: &mut CharacterSystem,
        sim: &mut SimWorld,
        look: Option<(f32, f32)>,
    ) -> Option<CameraPose> {
        for event in sim.drain_player_anim_events() {
            tracing::trace!(target: ANIMATION_EVENT_TARGET, "{event:?}");
        }
        let view = look
            .zip(sim.player_eye())
            .map(|((yaw, pitch), eye)| BodyView { eye, yaw, pitch });
        let leads_view = !sim.pipboy_presence().is_down();
        let (Some(view), Some(pose)) = (view, sim.player_pose(&mut self.pose)) else {
            self.hide(characters);
            return None;
        };
        let shown = match self.body.show(characters, pose, &view, leads_view) {
            Ok(shown) => self
                .pipboy
                .show(characters, &shown.carrier)
                .map(|()| shown.camera)
                .map_err(|error| {
                    error_once(&format!("first-person-pipboy:{error}"), || {
                        format!("first-person Pip-Boy: {error}")
                    });
                }),
            Err(error) => {
                error_once(&format!("first-person-body:{error}"), || {
                    format!("first-person body: {error}")
                });
                Err(())
            }
        };
        shown.unwrap_or_else(|()| {
            self.hide(characters);
            None
        })
    }

    /// The Pip-Boy's screen as seen through `view_proj` in a window `window_px` large; `None`
    /// while the body is not shown.
    pub fn pipboy_screen(&self, view_proj: Mat4, window_px: Vec2) -> Option<ProjectedScreen> {
        self.pipboy
            .joint_to_world()
            .map(|to_world| self.pipboy_screen.project(to_world, view_proj, window_px))
    }

    fn hide(&mut self, characters: &mut CharacterSystem) {
        self.body.hide(characters);
        self.pipboy.withdraw(characters);
    }
}

/// The Pip-Boy's model read for the wrist of `carrier`, and its screen surface.
pub(super) fn parse_pipboy(
    carrier: &Skeleton,
    def: &RigidAttachmentDef<'_>,
) -> Result<(ParsedAttachment, ScreenSurface), BodyError> {
    let parsed =
        CreatureRig::parse_rigid_attachment(carrier, def).map_err(BodyError::Attachment)?;
    let screen = parsed
        .mesh
        .parts
        .iter()
        .find(|part| part.node == PIPBOY_SCREEN_NODE)
        .map(|part| ScreenSurface::from_part(part, PIPBOY_GLASS_UV))
        .ok_or(BodyError::NoPipboyScreen(PIPBOY_SCREEN_NODE))?;
    Ok((parsed, screen))
}

pub(super) fn full_path(asset_root: &str, relative: &str) -> String {
    Path::new(asset_root)
        .join(relative)
        .to_string_lossy()
        .into_owned()
}
