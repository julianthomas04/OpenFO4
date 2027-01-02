//! The weapon in the first-person right hand: the parts it is drawn from, each riding the
//! `WEAPON` joint of the first-person skeleton at its place in the assembled weapon.

use std::collections::HashMap;
use std::hash::BuildHasher;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use glam::Mat4;

use super::attachment::{AttachmentError, CarrierPose, RigidAttachment};
use super::held_textures::HeldTextures;
use crate::assets::db::DbClient;
use crate::assets::db::weapon_models::WeaponModelRow;
use crate::assets::types::glb_key::glb_key;
use crate::assets::types::skinned_mesh::NodePlacement;
use crate::assets::types::weapon_assembly::{self, ModRow, MovedNode};
use crate::assets::types::weapon_model::{ConnectReadError, read_connect_info};
use crate::rendering::broken_asset::BrokenAsset;
use crate::rendering::gpu_driven::TextureHandle;
use crate::rendering::skinning::CharacterSystem;
use crate::rendering::skinning::materials::CharacterGpuContext;
use crate::rendering::skinning::rig::{CreatureLoadError, CreatureRig, RigidAttachmentDef};
use crate::rendering::texture_streaming::residency::TextureResidency;
use crate::rendering::texture_streaming::view_binding::ViewBinding;
use crate::sim::pipboy::PipBoyModel;
use crate::utils::{error_once, info_once, warn_once};

/// The first-person skeleton's joint the weapon's root rides. Read from the data: the first-person
/// skeleton has it under `RArm_Hand`, the clips' `Weapon` node is the same joint, and the root
/// node of the converted gun parts is named `WEAPON`.
pub const WEAPON_JOINT: &str = "WEAPON";

pub(super) fn weapon_textures_overdue(waited: Duration, waiting: Vec<String>) -> BrokenAsset {
    BrokenAsset::HeldWeaponTexturesOverdue { waited, waiting }
}

/// Added to the stem of a model's name for its first-person variant. ASSUMED, not read from a
/// record: the converted files come in pairs (`10mmGrip` and `10mmGrip_1`) and the `_1` ones have
/// more vertices, so they are taken for the first-person models. A vanilla first-person
/// screenshot of a gun would confirm it.
const FIRST_PERSON_SUFFIX: &str = "_1";
const NIF_EXTENSION: &str = ".nif";

#[derive(Debug, thiserror::Error)]
pub enum WeaponError {
    #[error("weapon {0} is not in the weapons table")]
    UnknownWeapon(String),
    #[error("weapon {0} names no model")]
    NoModel(String),
    #[error("weapon models: {0:#}; re-run the installer")]
    Database(anyhow::Error),
    #[error("weapon base model: {0}; re-run the installer")]
    BaseUnreadable(#[from] ConnectReadError),
    #[error("weapon {0} has no mesh to draw")]
    NothingToDraw(String),
    #[error("none of the {count} parts of weapon {form_key} loads; the first: {first}")]
    NoPartLoads {
        form_key: String,
        count: usize,
        first: Box<CreatureLoadError>,
    },
}

/// One model file of the weapon, placed in the weapon's space (the space of the `WEAPON` joint).
#[derive(Clone, Debug, PartialEq)]
pub struct WeaponPart {
    /// A database model path of the file drawn.
    pub model_path: String,
    pub part_to_weapon: Mat4,
    /// Nodes of the file that sit at a connect point of another part, in weapon space.
    pub moved_nodes: Vec<MovedNode>,
}

impl WeaponPart {
    pub fn node_placements(&self) -> Vec<NodePlacement<'_>> {
        self.moved_nodes
            .iter()
            .map(|node| NodePlacement {
                name: &node.name,
                to_joint: node.node_to_weapon,
            })
            .collect()
    }
}

/// The form key of the weapon in hand, as the inventory names it; `None` when no weapon is
/// equipped or the equipped one has no record.
pub fn equipped_weapon(model: &PipBoyModel) -> Option<String> {
    model.inventory.equipped_weapon()?.form_key.clone()
}

/// `model_path`'s first-person variant when its converted file exists, else `model_path` itself,
/// noted once per path.
fn first_person_model(asset_root: &Path, model_path: &str) -> String {
    let Some(stem) = strip_nif_extension(model_path) else {
        return model_path.to_owned();
    };
    if stem.to_ascii_lowercase().ends_with(FIRST_PERSON_SUFFIX) {
        return model_path.to_owned();
    }
    let variant = format!("{stem}{FIRST_PERSON_SUFFIX}{NIF_EXTENSION}");
    if asset_root.join(glb_key(&variant)).is_file() {
        return variant;
    }
    info_once(&format!("first-person-model-fallback:{model_path}"), || {
        format!("{model_path} has no first-person variant ({variant}); the plain model is drawn")
    });
    model_path.to_owned()
}

fn strip_nif_extension(model_path: &str) -> Option<&str> {
    let at = model_path.len().checked_sub(NIF_EXTENSION.len())?;
    model_path
        .get(at..)
        .filter(|tail| tail.eq_ignore_ascii_case(NIF_EXTENSION))
        .map(|_| &model_path[..at])
}

/// The parts of the weapon's first-person model with their places, the base first. Guns are
/// their base (a dummy root) plus the models of the default mods, each placed by matching its
/// attach point to a connect point of a placed part (`weapon_assembly::assemble`); other weapons
/// are the whole model, with their default mods the same way. The base is the record's
/// first-person model where it names one, else the base model's first-person variant.
pub fn plan_parts<S: BuildHasher>(
    asset_root: &Path,
    weapon: &WeaponModelRow,
    mods: &HashMap<String, ModRow, S>,
) -> Result<Vec<WeaponPart>, WeaponError> {
    let form_key = &weapon.form_key;
    let base = match (&weapon.fp_model_path, &weapon.model_path) {
        (Some(first_person), _) => first_person.clone(),
        (None, Some(model)) => first_person_model(asset_root, model),
        (None, None) => return Err(WeaponError::NoModel(form_key.clone())),
    };
    let base_connect = Arc::new(read_connect_info(asset_root, &base)?);
    let assembly = weapon_assembly::assemble(
        &base,
        base_connect,
        &weapon.default_mods,
        |key| {
            mods.get(key).map(|row| ModRow {
                model_path: row
                    .model_path
                    .as_deref()
                    .map(|path| first_person_model(asset_root, path)),
                attach_point_name: row.attach_point_name.clone(),
            })
        },
        |path| match read_connect_info(asset_root, path) {
            Ok(info) => Some(Arc::new(info)),
            Err(error) => {
                warn_once(&format!("first-person-weapon-part:{path}"), || {
                    format!("first-person weapon part: {error}")
                });
                None
            }
        },
    );
    if !assembly.unmatched.is_empty() || !assembly.unresolved.is_empty() {
        warn_once(&format!("first-person-weapon-assembly:{form_key}"), || {
            format!(
                "first-person weapon {form_key}: attach points without a connect point {:?}, mods without a readable model {:?}",
                assembly.unmatched, assembly.unresolved
            )
        });
    }
    if !assembly.unplaced_nodes.is_empty() {
        warn_once(&format!("first-person-weapon-nodes:{form_key}"), || {
            format!(
                "first-person weapon {form_key}: connect nodes without a connect point on another part stay where their file keeps them {:?}",
                assembly.unplaced_nodes
            )
        });
    }
    let parts: Vec<WeaponPart> = assembly
        .parts()
        .filter(|part| part.connect.has_geometry)
        .map(|part| WeaponPart {
            model_path: part.model_path.clone(),
            part_to_weapon: part.part_to_weapon,
            moved_nodes: part.moved_nodes.clone(),
        })
        .collect();
    if parts.is_empty() {
        return Err(WeaponError::NothingToDraw(form_key.clone()));
    }
    Ok(parts)
}

/// A weapon in the hand: one rigid attachment per part, all on the `WEAPON` joint.
pub struct HeldWeapon {
    parts: Vec<RigidAttachment>,
    textures: HeldTextures,
}

impl HeldWeapon {
    /// Loads the weapon `form_key` onto the `WEAPON` joint of `carrier`; it starts hidden. A part
    /// that does not load is reported once and left out; the weapon fails only when none loads.
    pub fn load(
        asset_root: &str,
        db: &DbClient,
        carrier: &CreatureRig,
        form_key: &str,
        gpu: &mut CharacterGpuContext,
    ) -> Result<Self, WeaponError> {
        let weapon = db
            .get_weapon_model(form_key)
            .map_err(WeaponError::Database)?
            .ok_or_else(|| WeaponError::UnknownWeapon(form_key.to_owned()))?;
        let mod_rows = db
            .get_mod_models(&weapon.default_mods)
            .map_err(WeaponError::Database)?
            .unwrap_or_default();
        let mods: HashMap<String, ModRow> = mod_rows
            .into_iter()
            .map(|row| (row.form_key, row.row))
            .collect();
        let plan = plan_parts(Path::new(asset_root), &weapon, &mods)?;

        let mut parts = Vec::new();
        let mut first_failure = None;
        for part in &plan {
            let path = Path::new(asset_root)
                .join(glb_key(&part.model_path))
                .to_string_lossy()
                .into_owned();
            let moved_nodes = part.node_placements();
            let def = RigidAttachmentDef {
                path: &path,
                joint: WEAPON_JOINT,
                root_transform: part.part_to_weapon,
                skipped_nodes: &[],
                moved_nodes: &moved_nodes,
                node_materials: &[],
            };
            match RigidAttachment::load(carrier, &def, gpu) {
                Ok(mut attachment) => {
                    attachment.set_hidden(true);
                    parts.push(attachment);
                }
                Err(error) => {
                    error_once(&format!("first-person-weapon-part-load:{path}"), || {
                        format!("first-person weapon part {path}: {error}")
                    });
                    first_failure.get_or_insert(error);
                }
            }
        }
        match first_failure {
            Some(first) if parts.is_empty() => Err(WeaponError::NoPartLoads {
                form_key: form_key.to_owned(),
                count: plan.len(),
                first: Box::new(first),
            }),
            _ => Ok(Self {
                parts,
                textures: HeldTextures::default(),
            }),
        }
    }

    pub fn set_hidden(&mut self, hidden: bool) {
        for part in &mut self.parts {
            part.set_hidden(hidden);
        }
    }

    fn texture_handles(&self) -> Vec<TextureHandle> {
        self.parts
            .iter()
            .flat_map(RigidAttachment::texture_refs)
            .collect()
    }

    /// Asks for the weapon's textures at full detail. Call every frame from the equip on: a weapon
    /// that is not drawn yet is no character of the system, whose demand sweep would miss it, and
    /// an unrequested texture is never loaded.
    pub fn note_texture_demand(&self, residency: &mut TextureResidency) {
        residency.note_full_detail(self.texture_handles());
    }

    /// Draws the weapon on the carrier as posed and placed this frame; while hidden, or until its
    /// textures are ready for the first time, takes it out.
    pub fn show(
        &mut self,
        system: &mut CharacterSystem,
        carrier: &CarrierPose<'_>,
        residency: &mut TextureResidency,
        binding: &ViewBinding,
    ) -> Result<(), AttachmentError> {
        let handles = self.texture_handles();
        if !self.textures.may_draw(
            &handles,
            residency,
            binding,
            Instant::now(),
            weapon_textures_overdue,
        ) {
            self.withdraw(system);
            return Ok(());
        }
        self.parts
            .iter_mut()
            .try_for_each(|part| part.show(system, carrier))
    }

    /// Takes every part out of the character system until shown again.
    pub fn withdraw(&mut self, system: &mut CharacterSystem) {
        for part in &mut self.parts {
            part.withdraw(system);
        }
    }

    /// Takes the weapon out of the character system for good and gives its textures back.
    pub fn retire(self, system: &mut CharacterSystem, gpu: &mut CharacterGpuContext) {
        for part in self.parts {
            part.retire(system, gpu);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::sim::inventory::{
        ApparelStats, DamageType, DamageValue, InventoryCategory, InventoryItem, ItemDetails,
        ItemId, WeaponStats,
    };

    fn item(key: Option<&str>, equipped: bool, details: ItemDetails) -> InventoryItem {
        InventoryItem {
            id: ItemId(0),
            form_key: key.map(str::to_owned),
            name: String::new(),
            category: InventoryCategory::Weapons,
            count: 1,
            weight: 1.0,
            value: 1,
            equipped,
            favourite: None,
            legendary: false,
            details,
        }
    }

    fn weapon_details() -> ItemDetails {
        ItemDetails::Weapon(WeaponStats {
            damage: vec![DamageValue {
                kind: DamageType::Physical,
                amount: 1.0,
            }],
            fire_rate: 1.0,
            range: 1.0,
            accuracy: 1.0,
            ammo_name: None,
        })
    }

    #[test]
    fn the_weapon_the_inventory_says_is_in_hand_is_the_one_carried() {
        let mut model = PipBoyModel::new(Arc::default());
        for stack in [
            item(Some("Spare"), false, weapon_details()),
            item(
                Some("Vest"),
                true,
                ItemDetails::Apparel(ApparelStats {
                    resistances: Vec::new(),
                    covers: Vec::new(),
                    slot_mask: 8,
                }),
            ),
            item(Some("Gun"), true, weapon_details()),
            item(Some("Other"), true, weapon_details()),
        ] {
            model.inventory.insert(stack);
        }
        assert_eq!(equipped_weapon(&model).as_deref(), Some("Gun"));
    }

    #[test]
    fn an_equipped_weapon_without_a_record_carries_nothing_rather_than_the_next_one() {
        let mut model = PipBoyModel::new(Arc::default());
        for stack in [
            item(None, true, weapon_details()),
            item(Some("Gun"), true, weapon_details()),
        ] {
            model.inventory.insert(stack);
        }
        assert_eq!(equipped_weapon(&model), None);
    }

    #[test]
    fn no_equipped_weapon_carries_nothing() {
        let mut model = PipBoyModel::new(Arc::default());
        assert_eq!(equipped_weapon(&model), None);
        model
            .inventory
            .insert(item(Some("Spare"), false, weapon_details()));
        assert_eq!(equipped_weapon(&model), None);
    }

    struct Models {
        root: tempfile::TempDir,
    }

    impl Models {
        fn new() -> Self {
            Self {
                root: tempfile::tempdir().unwrap(),
            }
        }

        /// Writes the converted model of `model_path` with `nodes` (glTF node objects).
        fn write(&self, model_path: &str, nodes: &str) {
            let path = self.root.path().join(glb_key(model_path));
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let json = format!(
                r#"{{"asset":{{"version":"2.0"}},"scenes":[{{"nodes":[0]}}],
                    "meshes":[{{"primitives":[]}}],"nodes":[{nodes}]}}"#
            );
            std::fs::write(path, json).unwrap();
        }

        fn plan(
            &self,
            weapon: &WeaponModelRow,
            mods: &[(&str, &str, &str)],
        ) -> Result<Vec<WeaponPart>, WeaponError> {
            let mods: HashMap<String, ModRow> = mods
                .iter()
                .map(|(key, path, attach)| {
                    (
                        (*key).to_owned(),
                        ModRow {
                            model_path: Some((*path).to_owned()),
                            attach_point_name: Some((*attach).to_owned()),
                        },
                    )
                })
                .collect();
            plan_parts(self.root.path(), weapon, &mods)
        }
    }

    fn weapon(model: Option<&str>, first_person: Option<&str>, mods: &[&str]) -> WeaponModelRow {
        WeaponModelRow {
            form_key: "W:T.esm".to_owned(),
            model_path: model.map(str::to_owned),
            fp_model_path: first_person.map(str::to_owned),
            default_mods: mods.iter().map(|key| (*key).to_owned()).collect(),
        }
    }

    const MESH_ROOT: &str = r#"{"name":"WEAPON","mesh":0}"#;
    const DUMMY_WITH_RECEIVER_POINT: &str = r#"{"name":"Dummy","extras":{"connect_parents":{"v":1,
        "points":[{"name":"P-Receiver","translation":[0,0,5],"rotation":[0,0,0,1],"scale":1.0}]}}}"#;

    fn paths(parts: &[WeaponPart]) -> Vec<&str> {
        parts.iter().map(|part| part.model_path.as_str()).collect()
    }

    #[test]
    fn a_gun_is_its_mods_first_person_parts_placed_on_the_dummy_base() {
        let models = Models::new();
        models.write(r"weapons\gun\dummy.nif", DUMMY_WITH_RECEIVER_POINT);
        models.write(r"weapons\gun\receiver.nif", MESH_ROOT);
        models.write(r"weapons\gun\receiver_1.nif", MESH_ROOT);

        let parts = models
            .plan(
                &weapon(Some(r"weapons\gun\dummy.nif"), None, &["R"]),
                &[("R", r"weapons\gun\receiver.nif", "ap_gun_receiver")],
            )
            .unwrap();

        assert_eq!(paths(&parts), [r"weapons\gun\receiver_1.nif"]);
        assert_eq!(
            parts[0].part_to_weapon,
            Mat4::from_translation(glam::Vec3::new(0.0, 0.0, 5.0)),
            "the receiver sits at the base's receiver connect point"
        );
    }

    #[test]
    fn a_part_without_a_first_person_variant_falls_back_to_its_plain_model() {
        let models = Models::new();
        models.write(r"weapons\gun\dummy.nif", DUMMY_WITH_RECEIVER_POINT);
        models.write(r"weapons\gun\receiver.nif", MESH_ROOT);

        let parts = models
            .plan(
                &weapon(Some(r"weapons\gun\dummy.nif"), None, &["R"]),
                &[("R", r"weapons\gun\receiver.nif", "ap_gun_receiver")],
            )
            .unwrap();

        assert_eq!(paths(&parts), [r"weapons\gun\receiver.nif"]);
    }

    #[test]
    fn the_records_first_person_model_is_the_base_of_a_weapon_that_has_one() {
        let models = Models::new();
        models.write(r"weapons\bat\bat.nif", MESH_ROOT);
        models.write(r"weapons\bat\bat_1.nif", MESH_ROOT);
        models.write(r"weapons\bat\hands.nif", MESH_ROOT);

        let named = models
            .plan(
                &weapon(
                    Some(r"weapons\bat\bat.nif"),
                    Some(r"weapons\bat\hands.nif"),
                    &[],
                ),
                &[],
            )
            .unwrap();
        let derived = models
            .plan(&weapon(Some(r"weapons\bat\bat.nif"), None, &[]), &[])
            .unwrap();

        assert_eq!(paths(&named), [r"weapons\bat\hands.nif"]);
        assert_eq!(paths(&derived), [r"weapons\bat\bat_1.nif"]);
    }

    #[test]
    fn a_mod_part_of_a_whole_model_weapon_is_placed_like_on_a_gun() {
        let models = Models::new();
        models.write(
            r"weapons\bat\bat_1.nif",
            r#"{"name":"Bat","mesh":0,"extras":{"connect_parents":{"v":1,
                "points":[{"name":"p-Material","translation":[0,1,0],"rotation":[0,0,0,1],"scale":1.0}]}}}"#,
        );
        models.write(r"weapons\bat\grip_1.nif", MESH_ROOT);

        let parts = models
            .plan(
                &weapon(Some(r"weapons\bat\bat.nif"), None, &["G"]),
                &[("G", r"weapons\bat\grip.nif", "ap_melee_Material")],
            )
            .unwrap();

        assert_eq!(
            paths(&parts),
            [r"weapons\bat\bat_1.nif", r"weapons\bat\grip_1.nif"]
        );
    }

    #[test]
    fn a_weapon_without_a_model_or_a_mesh_is_refused() {
        let models = Models::new();
        models.write(r"weapons\gun\dummy.nif", DUMMY_WITH_RECEIVER_POINT);

        assert!(matches!(
            models.plan(&weapon(None, None, &[]), &[]),
            Err(WeaponError::NoModel(_))
        ));
        assert!(matches!(
            models.plan(&weapon(Some(r"weapons\gun\dummy.nif"), None, &[]), &[]),
            Err(WeaponError::NothingToDraw(_))
        ));
    }

    #[test]
    fn an_unreadable_base_model_names_its_file() {
        let models = Models::new();
        let error = models
            .plan(&weapon(Some(r"weapons\gun\missing.nif"), None, &[]), &[])
            .unwrap_err();
        assert!(error.to_string().contains("missing.glb"), "{error}");
    }
}
