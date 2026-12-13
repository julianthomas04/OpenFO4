//! Which first-person meshes the player body draws: the race's naked skin where no equipped
//! armor covers its biped slots, plus the first-person models of the equipped armors' addons.
//!
//! Rules, from the installer data (see the report of the change that introduced this module):
//! - An addon applies to a body when its primary race or one of its additional races is the
//!   body's race or the race it wears the armor of (`RACE` RNAM, e.g. ghouls wear human armor).
//!   Established from the data: the ghoul's own skin addons name the ghoul race, while its armor
//!   addons name the human race and are the ones RNAM points to. Every applying addon of an armor
//!   is worn (an armor spreads over several addons, one per body part).
//! - Addons of one armor that share a biped slot are variants; their addon index tells them apart
//!   (light, medium and heavy plating). The variant whose index is the one the armor's default
//!   mods set wins (established from the data: the default of `Armor_Metal_ArmLeft` sets index 1,
//!   though its first addon in record order has index 2). Without such a variant, or without a
//!   default index, the first in record order wins (assumption: the data names no other rule; one
//!   armor links index 0 while its default mod sets 1).
//! - An addon without a first-person model for the sex draws nothing and covers nothing.
//! - The race's skin armor is resolved like any other armor. An addon of it is dropped when an
//!   equipped addon shares a biped slot bit with it.
//! - Priority only orders the result (low first); ties keep skin before armor, then input order.

use std::collections::HashSet;

use crate::assets::db::DbClient;
use crate::assets::db::armor_addons::ArmorAddonRow;
use crate::sim::pipboy::character::Sex;

/// Where a mesh comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutfitSource {
    /// The naked-skin armor of the race.
    RaceSkin,
    /// An equipped armor, by form key.
    Armor(String),
}

/// One mesh to draw on the first-person skeleton.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutfitMesh {
    /// Lower-case Meshes-relative path, as the installer stores it.
    pub model: String,
    /// Texture set form key the addon asks to skin the mesh with; `None` keeps the mesh's own
    /// textures.
    pub skin_texture: Option<String>,
    pub source: OutfitSource,
}

/// The meshes to draw, in draw order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FirstPersonOutfit {
    pub meshes: Vec<OutfitMesh>,
}

impl FirstPersonOutfit {
    pub fn model_paths(&self) -> Vec<&str> {
        self.meshes.iter().map(|mesh| mesh.model.as_str()).collect()
    }
}

struct Candidate {
    mesh: OutfitMesh,
    slots: u32,
    priority: u8,
}

pub struct OutfitResolver<'a> {
    db: &'a DbClient,
}

impl<'a> OutfitResolver<'a> {
    pub fn new(db: &'a DbClient) -> Self {
        Self { db }
    }

    /// The meshes for a body of `race` and `sex` wearing `equipped` (armor form keys, in the
    /// order the caller lists them, which only breaks ties between meshes of equal priority).
    /// Errors when the race is not in the database or a row is malformed.
    pub fn resolve(
        &self,
        race: &str,
        sex: Sex,
        equipped: &[impl AsRef<str>],
    ) -> anyhow::Result<FirstPersonOutfit> {
        let race_outfit = self.db.get_race_outfit(race)?;
        let wearing: Vec<&str> = std::iter::once(race)
            .chain(race_outfit.armor_race.as_deref())
            .collect();
        let mut worn = Vec::new();
        let mut seen = HashSet::new();
        for armor in equipped.iter().map(AsRef::as_ref) {
            if seen.insert(armor) {
                let source = OutfitSource::Armor(armor.to_owned());
                worn.extend(self.candidates(armor, &wearing, sex, &source)?);
            }
        }
        let covered = worn
            .iter()
            .fold(0, |slots, candidate| slots | candidate.slots);
        let skin = match race_outfit.skin {
            Some(skin) => self.candidates(&skin, &wearing, sex, &OutfitSource::RaceSkin)?,
            None => Vec::new(),
        };
        let mut drawn: Vec<Candidate> = skin
            .into_iter()
            .filter(|candidate| candidate.slots & covered == 0)
            .chain(worn)
            .collect();
        drawn.sort_by_key(|candidate| candidate.priority);
        Ok(FirstPersonOutfit {
            meshes: drawn.into_iter().map(|candidate| candidate.mesh).collect(),
        })
    }

    fn candidates(
        &self,
        armor: &str,
        wearing: &[&str],
        sex: Sex,
        source: &OutfitSource,
    ) -> anyhow::Result<Vec<Candidate>> {
        let default_index = self.db.get_default_addon_index(armor)?;
        let mut applying: Vec<(Option<u32>, Candidate)> = Vec::new();
        for addon in self.db.get_armor_addons(armor)? {
            if !wearing.iter().any(|race| addon.is_worn_by(race)) {
                continue;
            }
            let index = addon.addon_index;
            if let Some(candidate) = candidate_of(addon, sex, source) {
                applying.push((index, candidate));
            }
        }
        let mut order: Vec<usize> = (0..applying.len()).collect();
        order.sort_by_key(|&at| {
            let preferred = default_index.is_some() && applying[at].0 == default_index;
            !preferred
        });
        let mut taken = 0;
        let mut chosen = Vec::new();
        for at in order {
            if applying[at].1.slots & taken == 0 {
                taken |= applying[at].1.slots;
                chosen.push(at);
            }
        }
        chosen.sort_unstable();
        let mut slots: Vec<Option<Candidate>> = applying
            .into_iter()
            .map(|(_, candidate)| Some(candidate))
            .collect();
        let candidates = chosen
            .into_iter()
            .filter_map(|at| slots[at].take())
            .collect();
        Ok(candidates)
    }
}

fn candidate_of(addon: ArmorAddonRow, sex: Sex, source: &OutfitSource) -> Option<Candidate> {
    let (model, skin_texture, priority) = match sex {
        Sex::Male => (
            addon.male_fp_model,
            addon.skin_texture_male,
            addon.priority_male,
        ),
        Sex::Female => (
            addon.female_fp_model,
            addon.skin_texture_female,
            addon.priority_female,
        ),
    };
    Some(Candidate {
        mesh: OutfitMesh {
            model: model?,
            skin_texture,
            source: source.clone(),
        },
        slots: addon.biped_slots,
        priority,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::db::test_support::database_with;

    const BODY: u32 = 1 << 3;
    const HANDS: u32 = 0b11 << 4;
    const SCALP: u32 = 1 << 22;
    const ARM_OVER: u32 = 1 << 13;

    /// A race with a skin armor of body and hands addons, as the base game has it.
    fn world(extra: &str) -> DbClient {
        database_with(&format!(
            "INSERT INTO races (form_key, skin) VALUES ('Human', 'Skin'), ('Bare', NULL);
               INSERT INTO armor_addon_links VALUES ('Skin', 0, 'SkinHands', NULL), ('Skin', 1, 'SkinBody', NULL);
               INSERT INTO armor_addons (form_key, race, additional_races, biped_slots, male_fp_model, female_fp_model, priority_male, priority_female, skin_texture_male, skin_texture_female) VALUES
                 ('SkinHands', 'Human', NULL, {HANDS}, 'm\\hands.nif', 'f\\hands.nif', 0, 0, 'HandsM', 'HandsF'),
                 ('SkinBody', 'Human', NULL, {body_scalp}, 'm\\body.nif', 'f\\body.nif', 0, 0, 'BodyM', 'BodyF');
               {extra}",
            body_scalp = BODY | SCALP,
        ))
    }

    fn addon(key: &str, race: &str, additional: &str, slots: u32, male: &str, prio: u8) -> String {
        format!(
            "INSERT INTO armor_addons (form_key, race, additional_races, biped_slots, male_fp_model, female_fp_model, priority_male, priority_female, skin_texture_male, skin_texture_female) VALUES ('{key}', '{race}', {additional}, {slots}, {male}, 'f\\{key}.nif', {prio}, {prio}, NULL, 'Tex{key}');"
        )
    }

    fn link(armor: &str, ordinal: u32, addon: &str) -> String {
        format!("INSERT INTO armor_addon_links VALUES ('{armor}', {ordinal}, '{addon}', NULL);")
    }

    fn indexed_link(armor: &str, ordinal: u32, addon: &str, index: u32) -> String {
        format!("INSERT INTO armor_addon_links VALUES ('{armor}', {ordinal}, '{addon}', {index});")
    }

    fn models(db: &DbClient, sex: Sex, equipped: &[&str]) -> Vec<String> {
        OutfitResolver::new(db)
            .resolve("Human", sex, equipped)
            .unwrap()
            .meshes
            .into_iter()
            .map(|mesh| mesh.model)
            .collect()
    }

    #[test]
    fn nothing_equipped_draws_the_base_hands_and_body() {
        let db = world("");
        assert_eq!(
            models(&db, Sex::Male, &[] as &[&str]),
            [r"m\hands.nif", r"m\body.nif"]
        );
    }

    #[test]
    fn the_sex_picks_the_model_and_the_skin_texture() {
        let db = world("");
        let outfit = OutfitResolver::new(&db)
            .resolve("Human", Sex::Female, &[] as &[&str])
            .unwrap();
        assert_eq!(outfit.model_paths(), [r"f\hands.nif", r"f\body.nif"]);
        assert_eq!(outfit.meshes[0].skin_texture.as_deref(), Some("HandsF"));
        assert_eq!(outfit.meshes[0].source, OutfitSource::RaceSkin);
    }

    #[test]
    fn a_body_slot_suit_replaces_the_base_body_and_keeps_the_hands() {
        let db = world(&format!(
            "{} {}",
            link("Suit", 0, "SuitBody"),
            addon("SuitBody", "Human", "NULL", BODY, "'m\\suit.nif'", 0)
        ));
        let outfit = OutfitResolver::new(&db)
            .resolve("Human", Sex::Male, &["Suit"])
            .unwrap();
        assert_eq!(outfit.model_paths(), [r"m\hands.nif", r"m\suit.nif"]);
        assert_eq!(outfit.meshes[1].source, OutfitSource::Armor("Suit".into()));
        assert_eq!(outfit.meshes[1].skin_texture, None);
    }

    #[test]
    fn covering_only_the_scalp_bit_of_the_body_skin_hides_the_body_too() {
        let db = world(&format!(
            "{} {}",
            link("Hood", 0, "HoodAddon"),
            addon("HoodAddon", "Human", "NULL", SCALP, "'m\\hood.nif'", 0)
        ));
        assert_eq!(
            models(&db, Sex::Male, &["Hood"]),
            [r"m\hands.nif", r"m\hood.nif"]
        );
    }

    #[test]
    fn an_addon_without_a_model_for_the_sex_draws_and_hides_nothing() {
        let db = world(&format!(
            "{} {}",
            link("Gloves", 0, "GlovesAddon"),
            addon("GlovesAddon", "Human", "NULL", HANDS, "NULL", 10)
        ));
        assert_eq!(
            models(&db, Sex::Male, &["Gloves"]),
            [r"m\hands.nif", r"m\body.nif"]
        );
        assert_eq!(
            models(&db, Sex::Female, &["Gloves"]),
            [r"f\body.nif", r"f\GlovesAddon.nif"],
            "the same addon has a female model, replaces the hands and sorts after the body by priority"
        );
    }

    #[test]
    fn an_addon_applies_through_an_additional_race_but_not_to_other_races() {
        let db = world(&format!(
            "{} {} {} {}",
            link("Hat", 0, "ForOthers"),
            link("Hat", 1, "ForHuman"),
            addon(
                "ForOthers",
                "Dog",
                "'[\"Cat\"]'",
                ARM_OVER,
                "'m\\dog.nif'",
                0
            ),
            addon(
                "ForHuman",
                "Dog",
                "'[\"Human\"]'",
                ARM_OVER,
                "'m\\human.nif'",
                0
            )
        ));
        assert_eq!(
            models(&db, Sex::Male, &["Hat"]),
            [r"m\hands.nif", r"m\body.nif", r"m\human.nif"]
        );
    }

    #[test]
    fn every_applying_addon_of_an_armor_is_worn_when_their_slots_differ() {
        let db = world(&format!(
            "{} {} {} {}",
            link("Outfit", 0, "Torso"),
            link("Outfit", 1, "Sleeve"),
            addon("Torso", "Human", "NULL", BODY, "'m\\torso.nif'", 0),
            addon("Sleeve", "Human", "NULL", ARM_OVER, "'m\\sleeve.nif'", 0)
        ));
        assert_eq!(
            models(&db, Sex::Male, &["Outfit"]),
            [r"m\hands.nif", r"m\torso.nif", r"m\sleeve.nif"]
        );
    }

    #[test]
    fn addons_of_one_armor_sharing_a_slot_are_variants_and_the_first_wins() {
        let db = world(&format!(
            "{} {} {}",
            link("Armor", 0, "Light"),
            link("Armor", 1, "Heavy"),
            [
                addon("Light", "Human", "NULL", ARM_OVER, "'m\\light.nif'", 0),
                addon("Heavy", "Human", "NULL", ARM_OVER, "'m\\heavy.nif'", 0)
            ]
            .concat()
        ));
        assert_eq!(
            models(&db, Sex::Male, &["Armor"]),
            [r"m\hands.nif", r"m\body.nif", r"m\light.nif"]
        );
    }

    #[test]
    fn the_variant_the_default_mods_select_wins_over_record_order() {
        let db = world(&format!(
            "{} {} {} {} {} {}",
            indexed_link("Armor", 0, "Heavy", 3),
            indexed_link("Armor", 1, "Light", 1),
            addon("Heavy", "Human", "NULL", ARM_OVER, "'m\\heavy.nif'", 0),
            addon("Light", "Human", "NULL", ARM_OVER, "'m\\light.nif'", 0),
            "INSERT INTO armors (form_key, default_mods) VALUES ('Armor', '[\"Size\"]');",
            "INSERT INTO object_modifications (form_key, properties) VALUES ('Size', '[{\"value_type\":\"Int\",\"property\":\"AddonIndex\",\"function\":\"Set\",\"step\":0,\"values\":[1,0]}]');"
        ));
        assert_eq!(
            models(&db, Sex::Male, &["Armor"]),
            [r"m\hands.nif", r"m\body.nif", r"m\light.nif"]
        );
    }

    #[test]
    fn a_default_index_no_variant_has_leaves_record_order_in_charge() {
        let db = world(&format!(
            "{} {} {} {} {}",
            indexed_link("Armor", 0, "Heavy", 3),
            indexed_link("Armor", 1, "Light", 1),
            addon("Heavy", "Human", "NULL", ARM_OVER, "'m\\heavy.nif'", 0),
            addon("Light", "Human", "NULL", ARM_OVER, "'m\\light.nif'", 0),
            "INSERT INTO armors (form_key, default_mods) VALUES ('Armor', '[\"Size\"]');
             INSERT INTO object_modifications (form_key, properties) VALUES ('Size', '[{\"value_type\":\"Int\",\"property\":\"AddonIndex\",\"function\":\"Set\",\"step\":0,\"values\":[2,0]}]');"
        ));
        assert!(models(&db, Sex::Male, &["Armor"]).contains(&r"m\heavy.nif".to_owned()));
    }

    #[test]
    fn a_variant_without_a_model_does_not_block_the_next_variant() {
        let db = world(&format!(
            "{} {} {}",
            link("Armor", 0, "Bare"),
            link("Armor", 1, "Modelled"),
            [
                addon("Bare", "Human", "NULL", ARM_OVER, "NULL", 0),
                addon(
                    "Modelled",
                    "Human",
                    "NULL",
                    ARM_OVER,
                    "'m\\modelled.nif'",
                    0
                )
            ]
            .concat()
        ));
        assert!(models(&db, Sex::Male, &["Armor"]).contains(&r"m\modelled.nif".to_owned()));
    }

    #[test]
    fn meshes_are_ordered_by_priority_then_skin_before_armor_then_input_order() {
        let db = world(&format!(
            "{} {} {} {} {} {}",
            link("A", 0, "AAddon"),
            link("B", 0, "BAddon"),
            link("C", 0, "CAddon"),
            addon("AAddon", "Human", "NULL", 1 << 13, "'m\\a.nif'", 0),
            addon("BAddon", "Human", "NULL", 1 << 14, "'m\\b.nif'", 40),
            addon("CAddon", "Human", "NULL", 1 << 15, "'m\\c.nif'", 0)
        ));
        assert_eq!(
            models(&db, Sex::Male, &["B", "A", "C"]),
            [
                r"m\hands.nif",
                r"m\body.nif",
                r"m\a.nif",
                r"m\c.nif",
                r"m\b.nif"
            ]
        );
    }

    #[test]
    fn an_equipped_armor_listed_twice_is_drawn_once() {
        let db = world(&format!(
            "{} {}",
            link("Suit", 0, "SuitBody"),
            addon("SuitBody", "Human", "NULL", BODY, "'m\\suit.nif'", 0)
        ));
        let drawn = models(&db, Sex::Male, &["Suit", "Suit"]);
        assert_eq!(drawn.iter().filter(|m| *m == r"m\suit.nif").count(), 1);
    }

    #[test]
    fn a_race_without_a_skin_draws_only_the_equipped_armor() {
        let db = world(&format!(
            "{} {}",
            link("Suit", 0, "SuitBody"),
            addon("SuitBody", "Bare", "NULL", BODY, "'m\\suit.nif'", 0)
        ));
        let outfit = OutfitResolver::new(&db)
            .resolve("Bare", Sex::Male, &["Suit"])
            .unwrap();
        assert_eq!(outfit.model_paths(), [r"m\suit.nif"]);
    }

    #[test]
    fn a_race_wears_the_addons_of_its_armor_race_and_its_own_skin() {
        let db = world(&format!(
            "INSERT INTO races (form_key, skin, armor_race) VALUES ('Ghoul', 'GhoulSkin', 'Human');
             INSERT INTO armor_addon_links VALUES ('GhoulSkin', 0, 'GhoulBody', NULL);
             INSERT INTO armor_addons (form_key, race, biped_slots, male_fp_model) VALUES ('GhoulBody', 'Ghoul', {BODY}, 'm\\ghoul.nif');
             {} {}",
            link("Suit", 0, "SuitBody"),
            addon("SuitBody", "Human", "NULL", ARM_OVER, "'m\\suit.nif'", 0)
        ));
        let outfit = OutfitResolver::new(&db)
            .resolve("Ghoul", Sex::Male, &["Suit"])
            .unwrap();
        assert_eq!(outfit.model_paths(), [r"m\ghoul.nif", r"m\suit.nif"]);
    }

    #[test]
    fn a_skin_whose_addons_name_only_the_armor_race_still_applies() {
        let db = world(&format!(
            "INSERT INTO races (form_key, skin, armor_race) VALUES ('Ghoul', 'GhoulSkin', 'Human');
             INSERT INTO armor_addon_links VALUES ('GhoulSkin', 0, 'HumanBody', NULL);
             INSERT INTO armor_addons (form_key, race, biped_slots, male_fp_model) VALUES ('HumanBody', 'Human', {BODY}, 'm\\shared.nif');"
        ));
        let outfit = OutfitResolver::new(&db)
            .resolve("Ghoul", Sex::Male, &[] as &[&str])
            .unwrap();
        assert_eq!(outfit.model_paths(), [r"m\shared.nif"]);
    }

    #[test]
    fn without_a_default_index_variants_with_and_without_an_index_keep_record_order() {
        let db = world(&format!(
            "{} {} {} {}",
            indexed_link("Armor", 0, "Indexed", 1),
            link("Armor", 1, "Unindexed"),
            addon("Indexed", "Human", "NULL", ARM_OVER, "'m\\indexed.nif'", 0),
            addon(
                "Unindexed",
                "Human",
                "NULL",
                ARM_OVER,
                "'m\\unindexed.nif'",
                0
            ),
        ));
        let drawn = models(&db, Sex::Male, &["Armor"]);
        assert!(drawn.contains(&r"m\indexed.nif".to_owned()), "{drawn:?}");
        assert!(!drawn.contains(&r"m\unindexed.nif".to_owned()), "{drawn:?}");
    }

    #[test]
    fn the_variant_chosen_by_default_index_keeps_its_record_position_among_equal_priorities() {
        let db = world(&format!(
            "{} {} {} {} {} {}",
            indexed_link("Armor", 0, "First", 0),
            indexed_link("Armor", 1, "Second", 3),
            addon("First", "Human", "NULL", 1 << 14, "'m\\first.nif'", 0),
            addon("Second", "Human", "NULL", ARM_OVER, "'m\\second.nif'", 0),
            "INSERT INTO armors (form_key, default_mods) VALUES ('Armor', '[\"Size\"]');",
            "INSERT INTO object_modifications (form_key, properties) VALUES ('Size', '[{\"value_type\":\"Int\",\"property\":\"AddonIndex\",\"function\":\"Set\",\"step\":0,\"values\":[3,0]}]');"
        ));
        assert_eq!(
            models(&db, Sex::Male, &["Armor"]),
            [
                r"m\hands.nif",
                r"m\body.nif",
                r"m\first.nif",
                r"m\second.nif"
            ]
        );
    }

    #[test]
    fn an_unknown_race_is_an_error() {
        let db = world("");
        assert!(
            OutfitResolver::new(&db)
                .resolve("Nobody", Sex::Male, &[] as &[&str])
                .is_err()
        );
    }
}
