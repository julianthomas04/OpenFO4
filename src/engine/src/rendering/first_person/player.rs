//! The player's first-person body, posed every frame from the sim's player animation.

use std::path::Path;
use std::sync::Arc;

use egui::{Pos2, Rect, Vec2};
use glam::Mat4;

use crate::anim::actor::ActorEvent;
use crate::anim::actor::first_person::{
    FirstPersonAnimationError, GraphSeed, PLAYER_RACE, load_first_person_animation,
};
use crate::anim::skeleton::{Skeleton, Trs};
use crate::assets::db::DbClient;
use crate::rendering::first_person::attachment::RigidAttachment;
use crate::rendering::first_person::body::{
    BodyError, BodyView, FirstPersonBody, FollowedView, THIRD_PERSON_SKELETON,
};
use crate::rendering::first_person::carried::CarriedWeapon;
use crate::rendering::first_person::outfit::{body_paths, worn_armors};
use crate::rendering::first_person::weapon::{HeldWeapon, WeaponError, equipped_weapon};
use crate::rendering::pipboy::screen_mapping::{ProjectedScreen, ScreenSurface};
use crate::rendering::skinning::CharacterSystem;
use crate::rendering::skinning::materials::{CharacterGpuContext, NodeMaterial};
use crate::rendering::skinning::rig::{CreatureRig, ParsedAttachment, RigidAttachmentDef};
use crate::sim::pipboy::character::Sex;
use crate::sim::player_anim::PlayerAnimation;
use crate::sim::{MouseLookSettings, SimWorld};
use crate::startup::StartupError;
use crate::utils::error_once;

/// Log target of the player's animation events that nothing consumes yet.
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
    weapon: CarriedWeapon,
    pose: Vec<Trs>,
    wardrobe: Wardrobe,
}

/// Everything needed to dress the body again when the player's equipment changes.
struct Wardrobe {
    db: DbClient,
    asset_root: String,
    skeleton: Arc<Skeleton>,
    race: String,
    screen_material: u32,
    /// What the body is dressed for now.
    dressed_for: Dress,
}

/// What decides the body's meshes: the player's sex and equipped armors.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Dress {
    sex: Sex,
    worn: Vec<String>,
}

impl Dress {
    /// Takes `wanted` as the current dress; whether it differs from the one so far.
    fn change_to(&mut self, wanted: &Self) -> bool {
        if self == wanted {
            return false;
        }
        self.clone_from(wanted);
        true
    }
}

impl Wardrobe {
    fn load_body(
        &self,
        gpu: &mut CharacterGpuContext,
        dress: &Dress,
    ) -> Result<FirstPersonBody, BodyError> {
        let paths = body_paths(
            &self.asset_root,
            &self.db,
            &self.race,
            dress.sex,
            &dress.worn,
        )?;
        FirstPersonBody::load(
            gpu,
            &self.skeleton,
            &full_path(&self.asset_root, THIRD_PERSON_SKELETON),
            &paths,
        )
    }

    /// The weapon `form_key` for the hand of `body`. Its rigs copy the body's skeleton, so it is
    /// made again with every body.
    fn load_weapon(
        &self,
        body: &FirstPersonBody,
        form_key: &str,
        gpu: &mut CharacterGpuContext,
    ) -> Result<HeldWeapon, WeaponError> {
        HeldWeapon::load(&self.asset_root, &self.db, body.rig(), form_key, gpu)
    }

    /// The Pip-Boy for the wrist of `body`. Its rig copies the body's skeleton, so it is made
    /// again with every body.
    fn load_pipboy(
        &self,
        body: &FirstPersonBody,
        gpu: &mut CharacterGpuContext,
    ) -> Result<(RigidAttachment, ScreenSurface), BodyError> {
        let path = full_path(&self.asset_root, PIPBOY_MODEL);
        let def = RigidAttachmentDef {
            path: &path,
            joint: PIPBOY_JOINT,
            root_transform: Mat4::IDENTITY,
            skipped_nodes: &PIPBOY_SKIPPED_NODES,
            moved_nodes: &[],
            node_materials: &[NodeMaterial {
                node: PIPBOY_SCREEN_NODE,
                material_id: self.screen_material,
            }],
        };
        let (parsed, screen) = parse_pipboy(&body.rig().skeleton, &def)?;
        let pipboy = RigidAttachment::from_parsed(body.rig(), &def, &parsed, gpu)
            .map_err(BodyError::Attachment)?;
        Ok((pipboy, screen))
    }
}

impl FirstPersonPlayer {
    /// Starts the player's animation in `sim` and loads the body it poses, dressed as the player's
    /// race and equipment say, and the Pip-Boy on its wrist, whose screen draws with the material
    /// `screen_material`. `mouse_look` turns the view's turns into the animation's look input. `seed` chooses the
    /// animation graph's random choices.
    pub fn boot(
        asset_root: &str,
        db: DbClient,
        sim: &mut SimWorld,
        gpu: &mut CharacterGpuContext,
        screen_material: u32,
        mouse_look: MouseLookSettings,
        seed: GraphSeed,
    ) -> Result<Self, StartupError> {
        let animation = load_first_person_animation(asset_root, &db, seed)?;
        let weapon_keywords = db
            .get_weapon_keywords()
            .map_err(StartupError::WeaponKeywords)?;
        let equip_sounds = db
            .get_weapon_equip_sounds()
            .map_err(StartupError::WeaponEquipSounds)?;
        let weapon_editor_ids = db
            .get_weapons()
            .map_err(StartupError::WeaponEditorIds)?
            .unwrap_or_default()
            .into_iter()
            .filter_map(|weapon| Some((weapon.form_key, weapon.editor_id?)))
            .collect();
        sim.install_player_animation(Box::new(
            PlayerAnimation::new(animation.animator, weapon_keywords, mouse_look)
                .with_equip_sounds(equip_sounds)
                .with_weapon_editor_ids(weapon_editor_ids),
        ));
        let race = db
            .get_race_form_key(PLAYER_RACE)
            .map_err(FirstPersonAnimationError::Database)?
            .ok_or(FirstPersonAnimationError::NoPlayerRace)?;
        let dressed_for = current_dress(sim);
        let wardrobe = Wardrobe {
            db,
            asset_root: asset_root.to_owned(),
            skeleton: animation.skeleton,
            race,
            screen_material,
            dressed_for,
        };
        let body = wardrobe.load_body(gpu, &wardrobe.dressed_for)?;
        let (pipboy, pipboy_screen) = wardrobe.load_pipboy(&body, gpu)?;
        Ok(Self {
            body,
            pipboy,
            pipboy_screen,
            weapon: CarriedWeapon::default(),
            pose: Vec::new(),
            wardrobe,
        })
    }

    /// Dresses the body again when the player's sex or equipped armor changed. The old body keeps
    /// showing until the new one is ready; a failure is logged once and keeps the old body.
    fn redress(
        &mut self,
        characters: &mut CharacterSystem,
        sim: &SimWorld,
        gpu: &mut CharacterGpuContext,
    ) {
        let wanted = current_dress(sim);
        // Taken before the attempt on purpose: a rebuild that fails (missing file, bad mesh) is
        // not retried every frame, which would reload and log the same failure again and again;
        // the next change of the worn set tries again.
        if !self.wardrobe.dressed_for.change_to(&wanted) {
            return;
        }
        let body = match self.wardrobe.load_body(gpu, &wanted) {
            Ok(body) => body,
            Err(error) => return report_redress_failure(&wanted, &error),
        };
        let (pipboy, screen) = match self.wardrobe.load_pipboy(&body, gpu) {
            Ok(loaded) => loaded,
            Err(error) => {
                body.retire(characters, gpu);
                return report_redress_failure(&wanted, &error);
            }
        };
        let held = self.weapon.equipped().and_then(|form_key| {
            self.wardrobe
                .load_weapon(&body, form_key, gpu)
                .map_err(|error| report_weapon_failure(form_key, &error))
                .ok()
        });
        std::mem::replace(&mut self.body, body).retire(characters, gpu);
        std::mem::replace(&mut self.pipboy, pipboy).retire(characters, gpu);
        self.pipboy_screen = screen;
        for old in self.weapon.rebuild(held) {
            old.retire(characters, gpu);
        }
    }

    /// Takes the weapon the player has equipped in hand. Its model starts hidden and waits for the
    /// old weapon's holster to end where one is drawn; the animation then draws it.
    fn follow_equipped_weapon(
        &mut self,
        characters: &mut CharacterSystem,
        sim: &SimWorld,
        gpu: &mut CharacterGpuContext,
    ) {
        let wanted = equipped_weapon(sim.pipboy_snapshot().model);
        if wanted.as_deref() == self.weapon.equipped() {
            return;
        }
        let held = wanted.as_deref().and_then(|form_key| {
            self.wardrobe
                .load_weapon(&self.body, form_key, gpu)
                .map_err(|error| report_weapon_failure(form_key, &error))
                .ok()
        });
        for old in self.weapon.change_to(wanted, held) {
            old.retire(characters, gpu);
        }
    }

    fn weapon_drawn(
        &mut self,
        drawn: bool,
        characters: &mut CharacterSystem,
        gpu: &mut CharacterGpuContext,
    ) {
        for old in self.weapon.set_drawn(drawn) {
            old.retire(characters, gpu);
        }
    }

    /// Poses the body for this frame from the sim's player pose, looking along `look` (yaw and
    /// pitch); hides it without a look (free camera) or without a placed player. Returns the
    /// view on the animated camera bone and the channel keying the first-person field of view.
    pub fn sync(
        &mut self,
        characters: &mut CharacterSystem,
        sim: &mut SimWorld,
        gpu: &mut CharacterGpuContext,
        look: Option<(f32, f32)>,
    ) -> Option<FollowedView> {
        self.redress(characters, sim, gpu);
        self.follow_equipped_weapon(characters, sim, gpu);
        for event in sim.drain_player_anim_events() {
            match event {
                ActorEvent::WeaponShown => self.weapon_drawn(true, characters, gpu),
                ActorEvent::WeaponHidden => self.weapon_drawn(false, characters, gpu),
                other => tracing::trace!(target: ANIMATION_EVENT_TARGET, "{other:?}"),
            }
        }
        self.weapon.note_texture_demand(gpu.residency);
        let view = look
            .zip(sim.player_eye())
            .map(|((yaw, pitch), eye)| BodyView {
                eye,
                yaw,
                pitch,
                eye_drop: sim.player_eye_drop(),
            });
        let (Some(view), Some(pose)) = (view, sim.player_pose(&mut self.pose)) else {
            self.hide(characters);
            return None;
        };
        let shown = match self.body.show(characters, pose, &view) {
            Ok(shown) => self
                .pipboy
                .show(characters, &shown.carrier)
                .and_then(|()| match self.weapon.held_mut() {
                    Some(held) => held.show(
                        characters,
                        &shown.carrier,
                        gpu.residency,
                        gpu.texture_array.view_binding(),
                    ),
                    None => Ok(()),
                })
                .map(|()| shown.camera)
                .map_err(|error| {
                    error_once(&format!("first-person-attachment:{error}"), || {
                        format!("first-person Pip-Boy or weapon: {error}")
                    });
                }),
            Err(error) => {
                error_once(&format!("first-person-body:{error}"), || {
                    format!("first-person body: {error}")
                });
                Err(())
            }
        };
        shown.map_err(|()| self.hide(characters)).ok()
    }

    /// The Pip-Boy's screen as seen through `view_proj`, a view relative to the eye the body is
    /// placed by, in a window `window_px` large; `None` while the body is not shown.
    pub fn pipboy_screen(&self, view_proj: Mat4, window_px: Vec2) -> Option<ProjectedScreen> {
        self.pipboy
            .joint_to_view()
            .map(|to_view| self.pipboy_screen.project(to_view, view_proj, window_px))
    }

    fn hide(&mut self, characters: &mut CharacterSystem) {
        self.body.hide(characters);
        self.pipboy.withdraw(characters);
        if let Some(held) = self.weapon.held_mut() {
            held.withdraw(characters);
        }
    }
}

fn current_dress(sim: &SimWorld) -> Dress {
    let model = sim.pipboy_snapshot().model;
    Dress {
        sex: model.character.sex,
        worn: worn_armors(model),
    }
}

fn report_weapon_failure(form_key: &str, error: &WeaponError) {
    error_once(&format!("first-person-weapon:{form_key}:{error}"), || {
        format!("first-person weapon {form_key}: {error}")
    });
}

fn report_redress_failure(wanted: &Dress, error: &BodyError) {
    error_once(&format!("first-person-outfit:{error}"), || {
        format!("first-person outfit {:?}: {error}", wanted.worn)
    });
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

#[cfg(test)]
mod tests {
    use super::*;

    fn dress(sex: Sex, worn: &[&str]) -> Dress {
        Dress {
            sex,
            worn: worn.iter().map(|key| (*key).to_owned()).collect(),
        }
    }

    #[test]
    fn the_same_dress_needs_no_rebuild() {
        let mut current = dress(Sex::Male, &["A"]);
        assert!(!current.change_to(&dress(Sex::Male, &["A"])));
    }

    #[test]
    fn another_sex_or_worn_set_needs_a_rebuild_and_becomes_the_current_dress() {
        for wanted in [
            dress(Sex::Female, &["A"]),
            dress(Sex::Male, &["A", "B"]),
            dress(Sex::Male, &[]),
            dress(Sex::Male, &["B"]),
        ] {
            let mut current = dress(Sex::Male, &["A"]);
            assert!(current.change_to(&wanted), "{wanted:?}");
            assert_eq!(current, wanted);
            assert!(
                !current.change_to(&wanted),
                "a failed rebuild is not retried"
            );
        }
    }
}
