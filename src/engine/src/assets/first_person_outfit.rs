//! Which first-person meshes the player body draws: the race's naked skin where no equipped
//! armor covers its biped slots, plus the first-person models of the equipped armors' addons.
//!
//! Rules, from the installer data (see the report of the change that introduced this module):
//! - An addon applies to a race when it is the addon's primary race or one of its additional
//!   races; every applying addon of an armor is worn (an armor spreads over several addons, one
//!   per body part). Addons of one armor that share a biped slot are variants: the first in
//!   record order wins.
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
    /// order they were equipped). Errors when the race is not in the database or a row is
    /// malformed.
    pub fn resolve(
        &self,
        race: &str,
        sex: Sex,
        equipped: &[impl AsRef<str>],
    ) -> anyhow::Result<FirstPersonOutfit> {
        let mut worn = Vec::new();
        let mut seen = HashSet::new();
        for armor in equipped.iter().map(AsRef::as_ref) {
            if seen.insert(armor) {
                let source = OutfitSource::Armor(armor.to_owned());
                worn.extend(self.candidates(armor, race, sex, &source)?);
            }
        }
        let covered = worn
            .iter()
            .fold(0, |slots, candidate| slots | candidate.slots);
        let skin = match self.db.get_race_skin(race)? {
            Some(skin) => self.candidates(&skin, race, sex, &OutfitSource::RaceSkin)?,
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
        race: &str,
        sex: Sex,
        source: &OutfitSource,
    ) -> anyhow::Result<Vec<Candidate>> {
        let mut taken = 0;
        let mut candidates = Vec::new();
        for addon in self.db.get_armor_addons(armor)? {
            if !addon.is_worn_by(race) {
                continue;
            }
            let Some(candidate) = candidate_of(addon, sex, source) else {
                continue;
            };
            if candidate.slots & taken == 0 {
                taken |= candidate.slots;
                candidates.push(candidate);
            }
        }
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
    fn an_unknown_race_is_an_error() {
        let db = world("");
        assert!(
            OutfitResolver::new(&db)
                .resolve("Nobody", Sex::Male, &[] as &[&str])
                .is_err()
        );
    }
}
