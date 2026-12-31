//! The quest system as the machine's quest host: every [`QuestHost`] method is one call of the
//! quest system's seam, with the machine's identities turned into the quest system's keys and its
//! answers into forms of the native type their kind has.

use std::fmt::Display;

use super::identity;
use crate::papyrus::{
    HostForm, HostIdentity, HostInventoryError, InventoryHost, InventoryResult, PropertyInput,
    PropertyValue, QuestHost, QuestHostError, QuestResult, ScriptVm, VariableReader,
};
use crate::sim::scenes::SceneError;
use crate::sim::script_inventory::ScriptInventoryError;
use crate::sim::{
    AliasKey, AliasKind, LocationKey, QuestKey, RefKey, RefScriptType, ResetOutcome, ScriptContext,
    ScriptObject, ScriptRef, ScriptVariables, SimWorld,
};

const ACTOR: &str = "Actor";
const OBJECT_REFERENCE: &str = "ObjectReference";

/// The native type a script object has: a quest, or the alias type of the alias's kind (which
/// the data gives, whatever type a script declares the alias as).
pub(super) fn native_type_of_object(object: &ScriptObject) -> &'static str {
    match object {
        ScriptObject::Quest(_) => "Quest",
        ScriptObject::Alias { kind, .. } => match kind {
            AliasKind::Reference => "ReferenceAlias",
            AliasKind::Collection => "RefCollectionAlias",
            AliasKind::Location => "LocationAlias",
        },
    }
}

/// A quest or alias as a form of the machine.
pub(super) fn object_form(object: &ScriptObject) -> HostForm {
    HostForm {
        identity: identity(&object.host_key()),
        native_type: native_type_of_object(object).to_owned(),
    }
}

/// The property values with every quest and alias they name resolved through the quest system.
/// The machine knows a form by its key, so a value naming alias 3 of a quest becomes the form
/// `<quest>#alias3`, registered with the native type its kind gives (the quest itself as a
/// `Quest`). A value the quest system does not know (any other form, an alias of no known quest)
/// stays as it is; the machine makes a remaining alias value None.
pub(crate) fn resolve_properties(
    vm: &mut ScriptVm,
    sim: &SimWorld,
    properties: &[PropertyInput],
) -> Vec<PropertyInput> {
    properties
        .iter()
        .map(|property| PropertyInput {
            name: property.name.clone(),
            value: resolve_value(vm, sim, &property.value),
        })
        .collect()
}

fn resolve_value(vm: &mut ScriptVm, sim: &SimWorld, value: &PropertyValue) -> PropertyValue {
    match value {
        PropertyValue::Object { form, alias } => match sim.quest_resolve_object(form, *alias) {
            Ok(object) => {
                vm.register_form(&object_form(&object));
                PropertyValue::Object {
                    form: object.host_key(),
                    alias: None,
                }
            }
            Err(_) => value.clone(),
        },
        PropertyValue::Array(items) => PropertyValue::Array(
            items
                .iter()
                .map(|item| resolve_value(vm, sim, item))
                .collect(),
        ),
        PropertyValue::Struct(members) => {
            PropertyValue::Struct(resolve_properties(vm, sim, members))
        }
        other => other.clone(),
    }
}

pub(super) fn reference_form(reference: &ScriptRef) -> HostForm {
    HostForm {
        identity: identity(reference.key.as_str()),
        native_type: match reference.script_type {
            RefScriptType::Actor => ACTOR,
            RefScriptType::ObjectReference => OBJECT_REFERENCE,
        }
        .to_owned(),
    }
}

fn script_ref(form: &HostForm) -> ScriptRef {
    ScriptRef {
        key: RefKey::new(form.identity.key.as_str()),
        script_type: if form.native_type.eq_ignore_ascii_case(ACTOR) {
            RefScriptType::Actor
        } else {
            RefScriptType::ObjectReference
        },
    }
}

fn quest_key(quest: &HostIdentity) -> QuestKey {
    QuestKey::new(quest.key.as_str())
}

fn ref_key(reference: &HostIdentity) -> RefKey {
    RefKey::new(reference.key.as_str())
}

fn refused(error: impl Display) -> QuestHostError {
    QuestHostError::Refused(error.to_string())
}

/// Lets the quest system's conditions read the variables the running machine hands the native.
struct RunVariables<'a>(&'a dyn VariableReader);

impl ScriptVariables for RunVariables<'_> {
    fn quest_variable(&self, quest: &QuestKey, variable: &str) -> Option<f32> {
        self.0.quest_variable(&identity(quest.as_str()), variable)
    }

    fn reference_variable(&self, reference: &RefKey, script: &str, variable: &str) -> Option<f32> {
        self.0
            .reference_variable(&identity(reference.as_str()), script, variable)
    }
}

/// The quest system, lent to the machine for one run.
pub(crate) struct QuestSeam<'a> {
    sim: &'a mut SimWorld,
}

impl<'a> QuestSeam<'a> {
    pub(crate) fn new(sim: &'a mut SimWorld) -> Self {
        Self { sim }
    }

    fn alias(&self, alias: &HostIdentity) -> QuestResult<AliasKey> {
        match self.sim.quest_parse_object(&alias.key) {
            Ok(ScriptObject::Alias { key, .. }) => Ok(key),
            Ok(ScriptObject::Quest(_)) | Err(_) => {
                Err(QuestHostError::UnknownForm(alias.key.clone()))
            }
        }
    }
}

/// The host's refusal of the same cause as the sim's. A count of no units is the only way
/// `InvalidCount` reaches the seam, as the natives refuse a count below one themselves.
fn inventory_error(error: ScriptInventoryError) -> HostInventoryError {
    match error {
        ScriptInventoryError::UnknownItem { form } => HostInventoryError::UnknownItem { form },
        ScriptInventoryError::NotHeld { form } => HostInventoryError::NotHeld { form },
        ScriptInventoryError::InsufficientUnits {
            form,
            requested,
            held,
        } => HostInventoryError::InsufficientUnits {
            form,
            requested,
            held,
        },
        ScriptInventoryError::NotEquippable { form } => HostInventoryError::NotEquippable { form },
        ScriptInventoryError::NotEquipped { form } => HostInventoryError::NotEquipped { form },
        ScriptInventoryError::InvalidCount => HostInventoryError::InvalidCount { count: 0 },
        ScriptInventoryError::CountOverflow { form } => HostInventoryError::CountOverflow { form },
        ScriptInventoryError::CapsUnsupported => HostInventoryError::CapsUnsupported,
        ScriptInventoryError::EquipNotHeldPendingSource { form } => {
            HostInventoryError::EquipNotHeldPendingSource { form }
        }
        ScriptInventoryError::Pipboy(error) => HostInventoryError::Refused {
            reason: error.to_string(),
        },
    }
}

impl InventoryHost for QuestSeam<'_> {
    fn add_player_item(&mut self, item: &HostIdentity, count: u32) -> InventoryResult<()> {
        self.sim
            .script_add_item(&item.key, count)
            .map_err(inventory_error)
    }

    fn remove_player_item(&mut self, item: &HostIdentity, count: u32) -> InventoryResult<()> {
        self.sim
            .script_remove_item(&item.key, count)
            .map_err(inventory_error)
    }

    fn equip_player_item(&mut self, item: &HostIdentity) -> InventoryResult<()> {
        self.sim
            .script_equip_item(&item.key)
            .map_err(inventory_error)
    }

    fn unequip_player_item(&mut self, item: &HostIdentity) -> InventoryResult<()> {
        self.sim
            .script_unequip_item(&item.key)
            .map_err(inventory_error)
    }
}
impl QuestHost for QuestSeam<'_> {
    fn quest_start(
        &mut self,
        quest: &HostIdentity,
        variables: &dyn VariableReader,
    ) -> QuestResult<()> {
        let variables = RunVariables(variables);
        let context = ScriptContext {
            variables: &variables,
        };
        let started = self.sim.quest_start(&quest_key(quest), &context);
        started.map(|_| ()).map_err(refused)
    }

    fn quest_stop(
        &mut self,
        quest: &HostIdentity,
        variables: &dyn VariableReader,
    ) -> QuestResult<()> {
        let variables = RunVariables(variables);
        let context = ScriptContext {
            variables: &variables,
        };
        self.sim
            .quest_stop(&quest_key(quest), &context)
            .map_err(refused)
    }

    fn quest_reset(
        &mut self,
        quest: &HostIdentity,
        variables: &dyn VariableReader,
    ) -> QuestResult<()> {
        let variables = RunVariables(variables);
        let context = ScriptContext {
            variables: &variables,
        };
        match self.sim.quest_reset(&quest_key(quest), &context) {
            Ok(ResetOutcome::Reset | ResetOutcome::Restarted) => Ok(()),
            Ok(ResetOutcome::RestartFailed(error)) => Err(refused(error)),
            Err(error) => Err(refused(error)),
        }
    }

    fn quest_is_running(&self, quest: &HostIdentity) -> QuestResult<bool> {
        self.sim
            .quest_is_running(&quest_key(quest))
            .map_err(refused)
    }

    fn quest_is_starting(&self, quest: &HostIdentity) -> QuestResult<bool> {
        self.sim
            .quest_is_starting(&quest_key(quest))
            .map_err(refused)
    }

    fn quest_is_stopping(&self, quest: &HostIdentity) -> QuestResult<bool> {
        self.sim
            .quest_is_stopping(&quest_key(quest))
            .map_err(refused)
    }

    fn quest_is_stopped(&self, quest: &HostIdentity) -> QuestResult<bool> {
        self.sim
            .quest_is_stopped(&quest_key(quest))
            .map_err(refused)
    }

    fn quest_is_active(&self, quest: &HostIdentity) -> QuestResult<bool> {
        self.sim.quest_is_active(&quest_key(quest)).map_err(refused)
    }

    fn quest_is_completed(&self, quest: &HostIdentity) -> QuestResult<bool> {
        self.sim
            .quest_is_completed(&quest_key(quest))
            .map_err(refused)
    }

    fn quest_set_active(&mut self, quest: &HostIdentity, active: bool) -> QuestResult<()> {
        self.sim
            .quest_set_active(&quest_key(quest), active)
            .map_err(refused)
    }

    fn quest_complete_quest(
        &mut self,
        quest: &HostIdentity,
        variables: &dyn VariableReader,
    ) -> QuestResult<()> {
        let variables = RunVariables(variables);
        let context = ScriptContext {
            variables: &variables,
        };
        self.sim
            .quest_complete_quest(&quest_key(quest), &context)
            .map_err(refused)
    }

    fn quest_current_stage_id(&self, quest: &HostIdentity) -> QuestResult<i32> {
        self.sim
            .quest_get_current_stage_id(&quest_key(quest))
            .map_err(refused)
    }

    fn quest_is_stage_done(&self, quest: &HostIdentity, stage: i32) -> QuestResult<bool> {
        self.sim
            .quest_is_stage_done(&quest_key(quest), stage)
            .map_err(refused)
    }

    fn quest_set_current_stage_id(
        &mut self,
        quest: &HostIdentity,
        stage: i32,
        variables: &dyn VariableReader,
    ) -> QuestResult<()> {
        let variables = RunVariables(variables);
        let context = ScriptContext {
            variables: &variables,
        };
        self.sim
            .quest_set_current_stage_id(&quest_key(quest), stage, &context)
            .map_err(refused)
    }

    fn quest_has_objective(&self, quest: &HostIdentity, objective: i32) -> QuestResult<bool> {
        self.sim
            .quest_has_objective(&quest_key(quest), objective)
            .map_err(refused)
    }

    fn quest_is_objective_displayed(
        &self,
        quest: &HostIdentity,
        objective: i32,
    ) -> QuestResult<bool> {
        self.sim
            .quest_is_objective_displayed(&quest_key(quest), objective)
            .map_err(refused)
    }

    fn quest_is_objective_completed(
        &self,
        quest: &HostIdentity,
        objective: i32,
    ) -> QuestResult<bool> {
        self.sim
            .quest_is_objective_completed(&quest_key(quest), objective)
            .map_err(refused)
    }

    fn quest_is_objective_failed(&self, quest: &HostIdentity, objective: i32) -> QuestResult<bool> {
        self.sim
            .quest_is_objective_failed(&quest_key(quest), objective)
            .map_err(refused)
    }

    fn quest_set_objective_displayed(
        &mut self,
        quest: &HostIdentity,
        objective: i32,
        displayed: bool,
        force: bool,
    ) -> QuestResult<()> {
        self.sim
            .quest_set_objective_displayed(&quest_key(quest), objective, displayed, force)
            .map_err(refused)
    }

    fn quest_set_objective_completed(
        &mut self,
        quest: &HostIdentity,
        objective: i32,
        completed: bool,
    ) -> QuestResult<()> {
        self.sim
            .quest_set_objective_completed(&quest_key(quest), objective, completed)
            .map_err(refused)
    }

    fn quest_set_objective_failed(
        &mut self,
        quest: &HostIdentity,
        objective: i32,
        failed: bool,
    ) -> QuestResult<()> {
        self.sim
            .quest_set_objective_failed(&quest_key(quest), objective, failed)
            .map_err(refused)
    }

    fn quest_complete_all_objectives(&mut self, quest: &HostIdentity) -> QuestResult<()> {
        self.sim
            .quest_complete_all_objectives(&quest_key(quest))
            .map_err(refused)
    }

    fn quest_fail_all_objectives(&mut self, quest: &HostIdentity) -> QuestResult<()> {
        self.sim
            .quest_fail_all_objectives(&quest_key(quest))
            .map_err(refused)
    }

    fn quest_alias(&self, quest: &HostIdentity, alias_id: i32) -> QuestResult<HostForm> {
        self.sim
            .quest_get_alias(&quest_key(quest), alias_id)
            .map(|object| object_form(&object))
            .map_err(refused)
    }

    fn quest_update_current_instance_global(
        &mut self,
        quest: &HostIdentity,
        global: &HostIdentity,
    ) -> QuestResult<bool> {
        self.sim
            .quest_update_current_instance_global(&quest_key(quest), &global.key)
            .map_err(refused)
    }

    fn alias_owning_quest(&self, alias: &HostIdentity) -> QuestResult<HostForm> {
        let quest = self
            .sim
            .alias_get_owning_quest(&self.alias(alias)?)
            .map_err(refused)?;
        Ok(object_form(&ScriptObject::Quest(quest)))
    }

    fn ref_alias_reference(&self, alias: &HostIdentity) -> QuestResult<Option<HostForm>> {
        self.sim
            .ref_alias_get_reference(&self.alias(alias)?)
            .map(|reference| reference.as_ref().map(reference_form))
            .map_err(refused)
    }

    fn ref_alias_force_ref_to(
        &mut self,
        alias: &HostIdentity,
        reference: &HostForm,
    ) -> QuestResult<()> {
        let alias = self.alias(alias)?;
        self.sim
            .ref_alias_force_ref_to(&alias, &script_ref(reference))
            .map_err(refused)
    }

    fn ref_alias_clear(&mut self, alias: &HostIdentity) -> QuestResult<()> {
        let alias = self.alias(alias)?;
        self.sim.ref_alias_clear(&alias).map_err(refused)
    }

    fn ref_alias_apply_to_ref(
        &mut self,
        alias: &HostIdentity,
        reference: &HostIdentity,
    ) -> QuestResult<()> {
        let alias = self.alias(alias)?;
        self.sim
            .ref_alias_apply_to_ref(&alias, &ref_key(reference))
            .map_err(refused)
    }

    fn ref_alias_remove_from_ref(
        &mut self,
        alias: &HostIdentity,
        reference: &HostIdentity,
    ) -> QuestResult<()> {
        let alias = self.alias(alias)?;
        self.sim
            .ref_alias_remove_from_ref(&alias, &ref_key(reference))
            .map_err(refused)
    }

    fn location_alias_location(&self, alias: &HostIdentity) -> QuestResult<Option<HostForm>> {
        self.sim
            .location_alias_get_location(&self.alias(alias)?)
            .map(|location| {
                location.map(|location| HostForm {
                    identity: identity(location.as_str()),
                    native_type: "Location".to_owned(),
                })
            })
            .map_err(refused)
    }

    fn location_alias_force_location_to(
        &mut self,
        alias: &HostIdentity,
        location: &HostIdentity,
    ) -> QuestResult<()> {
        let alias = self.alias(alias)?;
        self.sim
            .location_alias_force_location_to(&alias, &LocationKey::new(location.key.as_str()))
            .map_err(refused)
    }

    fn location_alias_clear(&mut self, alias: &HostIdentity) -> QuestResult<()> {
        let alias = self.alias(alias)?;
        self.sim.location_alias_clear(&alias).map_err(refused)
    }

    fn collection_count(&self, alias: &HostIdentity) -> QuestResult<i32> {
        self.sim
            .collection_get_count(&self.alias(alias)?)
            .map_err(refused)
    }

    fn collection_get_at(&self, alias: &HostIdentity, index: i32) -> QuestResult<HostForm> {
        self.sim
            .collection_get_at(&self.alias(alias)?, index)
            .map(|reference| reference_form(&reference))
            .map_err(refused)
    }

    fn collection_find(
        &self,
        alias: &HostIdentity,
        reference: &HostIdentity,
    ) -> QuestResult<Option<i32>> {
        self.sim
            .collection_find(&self.alias(alias)?, &ref_key(reference))
            .map_err(refused)
    }

    fn collection_add_ref(
        &mut self,
        alias: &HostIdentity,
        reference: &HostForm,
    ) -> QuestResult<()> {
        let alias = self.alias(alias)?;
        self.sim
            .collection_add_ref(&alias, &script_ref(reference))
            .map_err(refused)
    }

    fn collection_remove_ref(
        &mut self,
        alias: &HostIdentity,
        reference: &HostIdentity,
    ) -> QuestResult<()> {
        let alias = self.alias(alias)?;
        self.sim
            .collection_remove_ref(&alias, &ref_key(reference))
            .map_err(refused)
    }

    fn collection_remove_all(&mut self, alias: &HostIdentity) -> QuestResult<()> {
        let alias = self.alias(alias)?;
        self.sim.collection_remove_all(&alias).map_err(refused)
    }

    fn global_value(&self, global: &HostIdentity) -> QuestResult<f32> {
        self.sim.global_value(&global.key).map_err(refused)
    }

    fn set_global_value(&mut self, global: &HostIdentity, value: f32) -> QuestResult<()> {
        self.sim
            .set_global_value(&global.key, value)
            .map_err(refused)
    }

    /// ASSUMED: only the player's eye is known as a place to look from; every other source sees
    /// nothing.
    fn has_direct_los(&self, source: &HostIdentity, target: &HostIdentity) -> bool {
        if source.key != super::PLAYER_REF {
            crate::utils::warn_once(&format!("los-source:{}", source.key), || {
                format!(
                    "HasDirectLOS from {}: only the player's sight is known, it sees nothing",
                    source.key
                )
            });
            return false;
        }
        self.sim.player_sees_reference(&target.key).unwrap_or(false)
    }

    fn scene_start(
        &mut self,
        scene: &HostIdentity,
        variables: &dyn VariableReader,
    ) -> QuestResult<()> {
        let variables = RunVariables(variables);
        let context = ScriptContext {
            variables: &variables,
        };
        self.sim
            .scene_start(&scene.key, &context)
            .map_err(scene_refusal)
    }

    fn scene_stop(&mut self, scene: &HostIdentity) -> QuestResult<()> {
        self.sim.scene_stop(&scene.key).map_err(scene_refusal)
    }

    fn scene_is_playing(&self, scene: &HostIdentity) -> QuestResult<bool> {
        self.sim.scene_is_playing(&scene.key).map_err(scene_refusal)
    }
}

fn scene_refusal(error: SceneError) -> QuestHostError {
    match error {
        SceneError::UnknownScene(scene) => QuestHostError::UnknownForm(scene),
        other => refused(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rendering::script_link::PLAYER_REF;
    use crate::sim::test_world::{
        SPAWN_AT, flat_world, pinned_prop, prop_box, spawned_at, world_with,
    };

    const TARGET: &str = "0A0000:Fallout4.esm";

    fn eye_height() -> f32 {
        spawned_at(flat_world(), SPAWN_AT).player_eye().unwrap().y
    }

    fn player_sees(sim: &mut SimWorld, source: &str, target: &str) -> bool {
        QuestSeam::new(sim).has_direct_los(&identity(source), &identity(target))
    }

    #[test]
    fn only_the_player_sees_and_only_what_is_loaded_and_unobstructed() {
        let y = eye_height();
        let mut open = spawned_at(
            world_with(&[pinned_prop(glam::Vec3::new(210.0, y, -100.0))]),
            SPAWN_AT,
        );
        assert!(player_sees(&mut open, PLAYER_REF, TARGET), "in the open");
        assert!(
            !player_sees(&mut open, "0A00FF:Fallout4.esm", TARGET),
            "another source"
        );
        assert!(
            !player_sees(&mut open, PLAYER_REF, "0A0099:Fallout4.esm"),
            "no collider"
        );

        let wall = prop_box(
            "meshes\\wall.glb",
            glam::Vec3::new(205.0, y, -100.0),
            glam::Vec3::new(0.2, 2.0, 2.0),
        );
        let mut hidden = spawned_at(
            world_with(&[pinned_prop(glam::Vec3::new(210.0, y, -100.0)), wall]),
            SPAWN_AT,
        );
        assert!(
            !player_sees(&mut hidden, PLAYER_REF, TARGET),
            "behind a wall"
        );
    }

    fn definition(form_key: &str, wearable: bool) -> crate::sim::inventory::ItemDefinition {
        use crate::sim::inventory::{
            ApparelStats, InventoryCategory, ItemDefinition, ItemDetails, ItemKind,
        };

        let (kind, category, details) = if wearable {
            (
                ItemKind::Armor,
                InventoryCategory::Apparel,
                ItemDetails::Apparel(ApparelStats {
                    resistances: Vec::new(),
                    covers: Vec::new(),
                    slot_mask: 8,
                }),
            )
        } else {
            (ItemKind::Misc, InventoryCategory::Misc, ItemDetails::Misc)
        };
        ItemDefinition {
            form_key: form_key.to_owned(),
            kind,
            editor_id: None,
            name: form_key.to_owned(),
            category,
            weight: 1.0,
            value: 1,
            details,
        }
    }

    fn catalog_world(items: Vec<crate::sim::inventory::ItemDefinition>) -> SimWorld {
        use crate::sim::pipboy::{MarkerDiscoveryStart, PipBoyCatalog};

        let mut sim = flat_world();
        sim.set_pipboy_catalog(
            std::sync::Arc::new(PipBoyCatalog {
                items,
                ..PipBoyCatalog::default()
            }),
            MarkerDiscoveryStart::All,
        );
        sim
    }

    fn held_error(form: &str, requested: u32, held: u32) -> Result<(), HostInventoryError> {
        Err(HostInventoryError::InsufficientUnits {
            form: form.to_owned(),
            requested,
            held,
        })
    }

    #[test]
    fn the_seam_adds_and_removes_on_the_players_inventory_by_the_items_key() {
        const KEY: &str = "0A0001:Test.esm";
        let mut sim = catalog_world(vec![definition(KEY, false)]);
        let item = identity(KEY);
        let mut seam = QuestSeam::new(&mut sim);

        assert_eq!(seam.add_player_item(&item, 3), Ok(()));
        assert_eq!(seam.remove_player_item(&item, 4), held_error(KEY, 4, 3));
        assert_eq!(seam.remove_player_item(&item, 2), Ok(()));
        assert_eq!(seam.remove_player_item(&item, 2), held_error(KEY, 2, 1));
        assert_eq!(seam.remove_player_item(&item, 1), Ok(()));
        assert_eq!(
            seam.remove_player_item(&item, 1),
            Err(HostInventoryError::NotHeld {
                form: KEY.to_owned()
            })
        );
    }

    #[test]
    fn the_seam_answers_a_refusal_with_the_cause_and_adds_nothing() {
        const KEY: &str = "0A0001:Test.esm";
        let mut sim = catalog_world(vec![definition(KEY, true)]);
        let item = identity(KEY);
        let mut seam = QuestSeam::new(&mut sim);

        assert_eq!(
            seam.add_player_item(&identity("0A00FF:Test.esm"), 1),
            Err(HostInventoryError::UnknownItem {
                form: "0A00FF:Test.esm".to_owned()
            })
        );
        assert_eq!(
            seam.equip_player_item(&item),
            Err(HostInventoryError::EquipNotHeldPendingSource {
                form: KEY.to_owned()
            })
        );
        assert_eq!(
            seam.remove_player_item(&item, 1),
            Err(HostInventoryError::NotHeld {
                form: KEY.to_owned()
            })
        );
    }

    #[test]
    fn the_seam_equips_and_unequips_a_held_item() {
        const KEY: &str = "0A0001:Test.esm";
        let mut sim = catalog_world(vec![definition(KEY, true)]);
        let item = identity(KEY);
        let mut seam = QuestSeam::new(&mut sim);
        let not_worn = || {
            Err(HostInventoryError::NotEquipped {
                form: KEY.to_owned(),
            })
        };

        assert_eq!(seam.add_player_item(&item, 1), Ok(()));
        assert_eq!(seam.unequip_player_item(&item), not_worn());
        assert_eq!(seam.equip_player_item(&item), Ok(()));
        assert_eq!(seam.unequip_player_item(&item), Ok(()));
        assert_eq!(seam.unequip_player_item(&item), not_worn());
    }
    #[test]
    fn every_script_inventory_error_becomes_the_host_error_of_the_same_cause() {
        use crate::sim::pipboy::PipBoyActionError;

        let form = || "F".to_owned();
        let cases = [
            (
                ScriptInventoryError::UnknownItem { form: form() },
                HostInventoryError::UnknownItem { form: form() },
            ),
            (
                ScriptInventoryError::NotHeld { form: form() },
                HostInventoryError::NotHeld { form: form() },
            ),
            (
                ScriptInventoryError::InsufficientUnits {
                    form: form(),
                    requested: 3,
                    held: 2,
                },
                HostInventoryError::InsufficientUnits {
                    form: form(),
                    requested: 3,
                    held: 2,
                },
            ),
            (
                ScriptInventoryError::NotEquippable { form: form() },
                HostInventoryError::NotEquippable { form: form() },
            ),
            (
                ScriptInventoryError::NotEquipped { form: form() },
                HostInventoryError::NotEquipped { form: form() },
            ),
            (
                ScriptInventoryError::InvalidCount,
                HostInventoryError::InvalidCount { count: 0 },
            ),
            (
                ScriptInventoryError::CountOverflow { form: form() },
                HostInventoryError::CountOverflow { form: form() },
            ),
            (
                ScriptInventoryError::CapsUnsupported,
                HostInventoryError::CapsUnsupported,
            ),
            (
                ScriptInventoryError::EquipNotHeldPendingSource { form: form() },
                HostInventoryError::EquipNotHeldPendingSource { form: form() },
            ),
            (
                ScriptInventoryError::Pipboy(PipBoyActionError::ZeroQuantity),
                HostInventoryError::Refused {
                    reason: PipBoyActionError::ZeroQuantity.to_string(),
                },
            ),
        ];

        for (error, expected) in cases {
            assert_eq!(inventory_error(error), expected);
        }
    }
}
