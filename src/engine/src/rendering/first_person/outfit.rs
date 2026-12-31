//! What the first-person body wears: the meshes the player's race and equipped armor give it, as
//! files of the converted installation.

use super::body::BodyError;
use super::player::{PIPBOY_MODEL, full_path};
use crate::assets::db::DbClient;
use crate::assets::first_person_outfit::OutfitResolver;
use crate::assets::types::glb_key::glb_key;
use crate::sim::inventory::ItemDetails;
use crate::sim::pipboy::PipBoyModel;
use crate::sim::pipboy::character::Sex;

/// The armors the player has equipped, by form key, in inventory order. Only apparel with a
/// record is worn.
pub fn worn_armors(model: &PipBoyModel) -> Vec<String> {
    let mut worn: Vec<_> = model
        .inventory
        .items
        .iter()
        .filter(|item| item.equipped && matches!(item.details, ItemDetails::Apparel(_)))
        .filter_map(|item| item.form_key.as_ref().map(|key| (item.id, key.clone())))
        .collect();
    worn.sort_by_key(|(id, _)| *id);
    worn.into_iter().map(|(_, key)| key).collect()
}

/// The full paths of the meshes a body of `race` and `sex` wearing `worn` is drawn with. The
/// Pip-Boy's armor addon is left out: its first-person model is the one the Pip-Boy attachment
/// already carries rigidly on the wrist (established from the data: the addon's model path is the
/// attachment's), and it does not load as a skinned body.
pub fn body_paths(
    asset_root: &str,
    db: &DbClient,
    race: &str,
    sex: Sex,
    worn: &[String],
) -> Result<Vec<String>, BodyError> {
    let outfit = OutfitResolver::new(db)
        .resolve(race, sex, worn)
        .map_err(BodyError::Outfit)?;
    Ok(outfit
        .meshes
        .iter()
        .map(|mesh| glb_key(&mesh.model))
        .filter(|key| !same_file(key, PIPBOY_MODEL))
        .map(|key| full_path(asset_root, &key))
        .collect())
}

fn same_file(a: &str, b: &str) -> bool {
    let normal = |path: &str| path.replace('\\', "/").to_ascii_lowercase();
    normal(a) == normal(b)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::assets::db::test_support::database_with;
    use crate::sim::inventory::{ApparelStats, InventoryCategory, InventoryItem, ItemId};

    fn stack(key: Option<&str>, equipped: bool, details: ItemDetails) -> InventoryItem {
        InventoryItem {
            id: ItemId(0),
            form_key: key.map(str::to_owned),
            name: String::new(),
            category: InventoryCategory::Apparel,
            count: 1,
            weight: 1.0,
            value: 1,
            equipped,
            favourite: None,
            legendary: false,
            details,
        }
    }

    fn apparel() -> ItemDetails {
        ItemDetails::Apparel(ApparelStats {
            resistances: Vec::new(),
            covers: Vec::new(),
            slot_mask: 8,
        })
    }

    #[test]
    fn only_equipped_apparel_with_a_record_is_worn_in_inventory_id_order() {
        let mut model = PipBoyModel::new(Arc::default());
        for item in [
            stack(Some("First"), true, apparel()),
            stack(Some("NotEquipped"), false, apparel()),
            stack(Some("Weapon"), true, ItemDetails::Misc),
            stack(None, true, apparel()),
            stack(Some("Last"), true, apparel()),
        ] {
            model.inventory.insert(item);
        }
        model.inventory.items.reverse();

        assert_eq!(worn_armors(&model), ["First", "Last"]);
    }

    #[test]
    fn the_pipboys_model_is_not_a_body_part() {
        let db = database_with(
            r"INSERT INTO races (form_key, skin) VALUES ('Human', NULL);
              INSERT INTO armor_addon_links VALUES ('Pipboy', 0, 'PipboyAddon', 0), ('Suit', 0, 'SuitAddon', 0);
              INSERT INTO armor_addons (form_key, race, biped_slots, male_fp_model) VALUES
                ('PipboyAddon', 'Human', 1073741824, 'pipboy\characterassets\pipboy.nif'),
                ('SuitAddon', 'Human', 8, 'clothes\suit.nif');",
        );
        let worn = ["Pipboy".to_owned(), "Suit".to_owned()];

        let paths = body_paths("root", &db, "Human", Sex::Male, &worn).unwrap();

        assert_eq!(paths.len(), 1);
        assert!(
            paths[0].to_ascii_lowercase().ends_with("suit.glb"),
            "{paths:?}"
        );
    }

    #[test]
    fn a_resolver_error_is_reported_as_an_outfit_error() {
        let db = database_with("");
        let error = body_paths("root", &db, "Nobody", Sex::Male, &[]).unwrap_err();
        assert!(matches!(error, BodyError::Outfit(_)), "{error}");
    }

    #[test]
    fn what_a_script_equips_unequips_and_removes_is_what_the_body_is_dressed_in() {
        use crate::sim::inventory::{ItemDefinition, ItemKind};
        use crate::sim::pipboy::{MarkerDiscoveryStart, PipBoyCatalog};
        use crate::sim::test_world::flat_world;

        let suit = ItemDefinition {
            form_key: "Suit".to_owned(),
            kind: ItemKind::Armor,
            editor_id: None,
            name: "Suit".to_owned(),
            category: InventoryCategory::Apparel,
            weight: 1.0,
            value: 1,
            details: apparel(),
        };
        let mut sim = flat_world();
        sim.set_pipboy_catalog(
            Arc::new(PipBoyCatalog {
                items: vec![suit],
                ..PipBoyCatalog::default()
            }),
            MarkerDiscoveryStart::All,
        );
        let dressed = |sim: &crate::sim::SimWorld| worn_armors(sim.pipboy_snapshot().model);
        sim.script_add_item("Suit", 1).unwrap();

        sim.script_equip_item("Suit").unwrap();
        assert_eq!(dressed(&sim), ["Suit"]);
        sim.script_unequip_item("Suit").unwrap();
        assert_eq!(dressed(&sim), Vec::<String>::new());
        sim.script_equip_item("Suit").unwrap();
        sim.script_remove_item("Suit", 1).unwrap();

        assert_eq!(dressed(&sim), Vec::<String>::new());
    }
}
