//! What the quest system knows about the world from the data: placed references, cells,
//! locations and NPC bases, as alias fills and their conditions ask about them. Built once at
//! install; what the data holds does not change while the game runs, because the engine has no
//! enable, disable or death of its own yet. The references quests create (`created`) come and go.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Once;

use super::created::CreatedRefs;
use super::keys::RefKey;
use super::rules;
use crate::assets::db::quest_world::{CellRow, NpcRow, QuestWorldRows};
use crate::assets::db::quests::{LocationRefList, QuestCatalog};
use crate::conditions::{PLAYER_BASE, PLAYER_REF};

/// Placed NPC major record flag `StartsDead` (Mutagen 0.50.1 `PlacedNpc.MajorFlag`).
const ACTOR_STARTS_DEAD: u32 = 0x200;
/// NPC flag `Female` (Mutagen 0.50.1 `Npc.Flag`).
const NPC_FEMALE: u32 = 0x1;
/// The template use groups (Mutagen 0.50.1 `Npc.TemplateActorType`) as bit positions.
const TEMPLATE_TRAITS: u8 = 0;
const TEMPLATE_FACTIONS: u8 = 2;
const TEMPLATE_KEYWORDS: u8 = 12;
/// Template chains longer than this are treated as unresolvable (the data could loop).
const MAX_TEMPLATE_DEPTH: usize = 16;

/// The space a reference stands in; distances are measured only within one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Space {
    Worldspace(String),
    Interior(String),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PlacedReference {
    pub(crate) base: String,
    pub(crate) cell: Option<String>,
    pub(crate) space: Option<Space>,
    /// Bethesda units.
    /// `None` when the database holds no position.
    pub(crate) position: Option<[f64; 3]>,
    pub(crate) persistent: bool,
    pub(crate) initially_hidden: bool,
    /// Placed actors: whether they start dead; `None` for other references and for a database
    /// without the record flags.
    pub(crate) dead: Option<bool>,
    pub(crate) actor: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct LocationFacts {
    parent: Option<String>,
    children: Vec<String>,
    keywords: BTreeSet<String>,
    /// The static reference list: marker reference and its type, in record order.
    static_entries: Vec<(RefKey, String)>,
}

/// An NPC's traits after its templates; each `None` is unknown (a leveled template, a missing
/// table, or a voice type the record leaves to the race).
#[derive(Clone, Debug, Default, PartialEq)]
struct ActorBase {
    race: Option<String>,
    voice_type: Option<String>,
    female: Option<bool>,
    factions: Option<BTreeSet<String>>,
    keywords: Option<BTreeSet<String>>,
}

/// The linked references, both ways.
#[derive(Clone, Debug, Default, PartialEq)]
struct LinkedRefs {
    /// Reference to its links in link order: keyword (`None` for the link without one) and target.
    forward: HashMap<RefKey, Vec<(Option<String>, String)>>,
    /// Target to the references that link to it.
    backward: HashMap<RefKey, Vec<RefKey>>,
}

/// Where a reference is, as far as the facts know.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReferenceLocation<'a> {
    /// A reference the facts do not hold; the player until the engine reports where it is.
    Unknown,
    Nowhere,
    At(&'a str),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum PlayerLocation {
    #[default]
    Unreported,
    Nowhere,
    At(String),
}

/// Where the player stands, as the world streaming knows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlayerPlace {
    pub worldspace: String,
    /// The interior cell the player is in; `None` outdoors.
    pub interior_cell: Option<String>,
    /// The exterior grid cell under the player, read only outdoors.
    pub grid: (i32, i32),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WorldFacts {
    references: HashMap<RefKey, PlacedReference>,
    /// The references a search outside the loaded area can find, and the player, in form key
    /// order.
    searchable: Vec<RefKey>,
    actors_by_base: HashMap<String, Vec<RefKey>>,
    cell_locations: HashMap<String, String>,
    /// Exterior cells by worldspace and grid position.
    exterior_cells: HashMap<String, HashMap<(i32, i32), String>>,
    /// The worldspace of each worldspace persistent cell, by cell.
    /// The worldspace persistent cells, with their worldspace when the database names one.
    persistent_cells: HashMap<String, Option<String>>,
    /// Where the player is, as the engine last reported: unknown until the first report.
    player_location: PlayerLocation,
    locations: BTreeMap<String, LocationFacts>,
    ref_types: HashMap<RefKey, BTreeSet<String>>,
    /// The location a persistent or unique list names a reference at.
    listed_locations: HashMap<RefKey, String>,
    actor_bases: HashMap<String, ActorBase>,
    form_lists: HashMap<String, Vec<String>>,
    /// `None` for a database without the linked reference table.
    linked_refs: Option<LinkedRefs>,
    /// NPC base and location names by form key.
    names: HashMap<String, String>,
    /// The references create-reference aliases made; they stand where their anchor stands.
    created: CreatedRefs,
    /// The keywords of the item bases whose record stores a keyword list (`items.keywords`).
    item_keywords: HashMap<String, BTreeSet<String>>,
    /// The keywords of every keyword-carrying record, when the `form_keywords` table exists.
    form_keywords: Option<HashMap<String, BTreeSet<String>>>,
}

impl WorldFacts {
    pub fn build(rows: &QuestWorldRows, catalog: &QuestCatalog) -> Self {
        let npcs: HashMap<&str, &NpcRow> = rows
            .npcs
            .iter()
            .map(|npc| (npc.form_key.as_str(), npc))
            .collect();
        let spaces: HashMap<&str, Space> = rows
            .cells
            .iter()
            .filter_map(|cell| {
                let space = if cell.interior {
                    Space::Interior(cell.form_key.clone())
                } else {
                    Space::Worldspace(cell.worldspace.clone()?)
                };
                Some((cell.form_key.as_str(), space))
            })
            .collect();
        let mut facts = Self {
            actor_bases: resolve_actor_bases(rows, &npcs),
            cell_locations: rows
                .cells
                .iter()
                .filter_map(|cell| Some((cell.form_key.clone(), cell.location.clone()?)))
                .collect(),
            exterior_cells: exterior_cells(&rows.cells),
            persistent_cells: rows
                .cells
                .iter()
                .filter(|cell| cell.persistent)
                .map(|cell| (cell.form_key.clone(), cell.worldspace.clone()))
                .collect(),
            form_lists: rows
                .form_lists
                .iter()
                .map(|list| (list.form_key.clone(), list.entries.clone()))
                .collect(),
            linked_refs: rows.linked_refs.as_ref().map(|links| {
                let mut index = LinkedRefs::default();
                for link in links {
                    let reference = RefKey::new(link.reference.as_str());
                    index
                        .backward
                        .entry(RefKey::new(link.target.as_str()))
                        .or_default()
                        .push(reference.clone());
                    index
                        .forward
                        .entry(reference)
                        .or_default()
                        .push((link.keyword.clone(), link.target.clone()));
                }
                index
            }),
            names: rows.names.clone(),
            item_keywords: rows
                .item_keywords
                .iter()
                .map(|(item, keywords)| (item.clone(), keywords.iter().cloned().collect()))
                .collect(),
            form_keywords: rows.form_keywords.as_ref().map(|forms| {
                forms
                    .iter()
                    .map(|(form, keywords)| (form.clone(), keywords.iter().cloned().collect()))
                    .collect()
            }),
            ..Self::default()
        };
        let without_worldspace = facts
            .persistent_cells
            .values()
            .filter(|worldspace| worldspace.is_none())
            .count();
        if without_worldspace > 0 {
            tracing::warn!(
                "quests: {without_worldspace} persistent cells name no worldspace; the references in them have no location"
            );
        }
        for row in &rows.references {
            let key = RefKey::new(row.form_key.as_str());
            let actor = npcs.contains_key(row.base.as_str());
            let space = row
                .cell
                .as_deref()
                .and_then(|cell| spaces.get(cell))
                .cloned();
            if actor {
                facts
                    .actors_by_base
                    .entry(row.base.clone())
                    .or_default()
                    .push(key.clone());
            }
            if rules::searchable_outside_loaded_area(row.persistent) {
                facts.searchable.push(key.clone());
            }
            facts.references.insert(
                key,
                PlacedReference {
                    base: row.base.clone(),
                    cell: row.cell.clone(),
                    space,
                    position: row.position,
                    persistent: row.persistent,
                    initially_hidden: row.initially_hidden,
                    dead: actor
                        .then(|| row.record_flags.map(|flags| flags & ACTOR_STARTS_DEAD != 0))
                        .flatten(),
                    actor,
                },
            );
        }
        facts.searchable.push(RefKey::new(PLAYER_REF));
        facts.searchable.sort();
        for location in &rows.locations {
            facts.locations.insert(
                location.form_key.clone(),
                LocationFacts {
                    parent: location.parent.clone(),
                    keywords: location.keywords.iter().cloned().collect(),
                    ..LocationFacts::default()
                },
            );
        }
        let links: Vec<(String, String)> = facts
            .locations
            .iter()
            .filter_map(|(key, location)| Some((location.parent.clone()?, key.clone())))
            .collect();
        for (parent, child) in links {
            if let Some(parent) = facts.locations.get_mut(&parent) {
                parent.children.push(child);
            }
        }
        facts.add_catalog_lists(catalog);
        facts
    }

    /// The reference types and location lists the catalog holds.
    fn add_catalog_lists(&mut self, catalog: &QuestCatalog) {
        for (reference, types) in &catalog.placed_ref_types {
            self.ref_types
                .entry(RefKey::new(reference.as_str()))
                .or_default()
                .extend(types.iter().cloned());
        }
        let mut owners: Vec<&String> = catalog.location_entries.keys().collect();
        owners.sort();
        for owner in owners {
            for entry in &catalog.location_entries[owner] {
                let Some(reference) = entry.reference.as_deref().map(RefKey::new) else {
                    continue;
                };
                match entry.list {
                    LocationRefList::Static => {
                        let Some(ref_type) = entry.ref_type.clone() else {
                            continue;
                        };
                        self.ref_types
                            .entry(reference.clone())
                            .or_default()
                            .insert(ref_type.clone());
                        self.locations
                            .entry(owner.clone())
                            .or_default()
                            .static_entries
                            .push((reference, ref_type));
                    }
                    LocationRefList::Unique | LocationRefList::Persistent => {
                        let at =
                            rules::listed_location(entry.list, owner, entry.at_location.as_deref());
                        self.listed_locations
                            .entry(reference)
                            .or_insert_with(|| at.to_owned());
                    }
                }
            }
        }
    }

    /// The name of a location, if the data gives it one.
    pub(crate) fn location_name(&self, location: &str) -> Option<&str> {
        self.locations
            .contains_key(location)
            .then(|| self.names.get(location).map(String::as_str))
            .flatten()
    }

    /// The name of a placed reference's base object, if known. Only NPC bases carry a name here.
    pub(crate) fn reference_name(&self, reference: &str) -> Option<&str> {
        let placed = self.known_reference(reference)?;
        self.names.get(&placed.base).map(String::as_str)
    }

    /// A reference the data places. Searches look only at these.
    pub(crate) fn reference(&self, reference: &str) -> Option<&PlacedReference> {
        self.references.get(reference)
    }

    /// A placed reference, or one a quest created.
    pub(crate) fn known_reference(&self, reference: &str) -> Option<Cow<'_, PlacedReference>> {
        match self.references.get(reference) {
            Some(placed) => Some(Cow::Borrowed(placed)),
            None => self.created.placed(reference).map(Cow::Owned),
        }
    }

    pub(crate) fn created(&self) -> &CreatedRefs {
        &self.created
    }

    /// Whether the form is an NPC, so a reference to it is an actor.
    pub(crate) fn is_actor_base(&self, base: &str) -> bool {
        self.actor_bases.contains_key(base)
    }

    /// The placed actors of an NPC base; the player for the player's base.
    pub(crate) fn actors_of(&self, base: &str) -> Vec<RefKey> {
        if base == PLAYER_BASE {
            return vec![RefKey::new(PLAYER_REF)];
        }
        self.actors_by_base.get(base).cloned().unwrap_or_default()
    }

    /// The references a search outside the loaded area can find, and the player, in form key
    /// order.
    pub(crate) fn searchable_references(&self) -> &[RefKey] {
        &self.searchable
    }

    /// Every location, in form key order.
    pub(crate) fn locations(&self) -> impl Iterator<Item = &str> {
        self.locations.keys().map(String::as_str)
    }

    pub(crate) fn has_location(&self, location: &str) -> bool {
        self.locations.contains_key(location)
    }

    /// The static entries of `location` with this reference type, in search order.
    pub(crate) fn references_of_type(&self, location: &str, ref_type: &str) -> Vec<RefKey> {
        rules::location_search_order(location, |key| {
            self.locations
                .get(key)
                .map_or_default(|facts| facts.children.clone())
        })
        .into_iter()
        .filter_map(|key| self.locations.get(&key))
        .flat_map(|facts| &facts.static_entries)
        .filter(|(_, entry_type)| entry_type == ref_type)
        .map(|(reference, _)| reference.clone())
        .collect()
    }

    /// The location of the cell at `place`; `None` for a cell the data names no location for and
    /// for a cell it does not hold.
    pub(crate) fn location_at(&self, place: &PlayerPlace) -> Option<&str> {
        let cell = match &place.interior_cell {
            Some(cell) => cell,
            None => self
                .exterior_cells
                .get(&place.worldspace)?
                .get(&place.grid)?,
        };
        self.cell_locations.get(cell).map(String::as_str)
    }

    /// What the engine last reported for the player: unknown before any report.
    pub(crate) fn player_location(&self) -> ReferenceLocation<'_> {
        match &self.player_location {
            PlayerLocation::Unreported => ReferenceLocation::Unknown,
            PlayerLocation::Nowhere => ReferenceLocation::Nowhere,
            PlayerLocation::At(location) => ReferenceLocation::At(location),
        }
    }

    pub(crate) fn set_player_location(&mut self, location: Option<&str>) {
        self.player_location = location.map_or(PlayerLocation::Nowhere, |location| {
            PlayerLocation::At(location.to_owned())
        });
    }

    /// The current location of a reference.
    pub(crate) fn reference_location(&self, reference: &str) -> ReferenceLocation<'_> {
        if reference == PLAYER_REF {
            return self.player_location();
        }
        let Some(placed) = self.known_reference(reference) else {
            return ReferenceLocation::Unknown;
        };
        let cell_location = placed
            .cell
            .as_deref()
            .and_then(|cell| {
                rules::location_cell_of_reference(
                    cell,
                    self.persistent_cells.get(cell).map_or(
                        rules::CellKind::Ordinary,
                        |worldspace| rules::CellKind::Persistent {
                            worldspace: worldspace.as_deref(),
                        },
                    ),
                    placed.position,
                    |worldspace, grid| {
                        self.exterior_cells
                            .get(worldspace)?
                            .get(&grid)
                            .map(String::as_str)
                    },
                )
            })
            .and_then(|cell| self.cell_locations.get(cell))
            .map(String::as_str);
        rules::reference_location(
            self.listed_locations.get(reference).map(String::as_str),
            cell_location,
        )
        .map_or(ReferenceLocation::Nowhere, ReferenceLocation::At)
    }

    /// Whether `location` is `ancestor` or lies below it.
    pub(crate) fn location_within(&self, location: &str, ancestor: &str) -> bool {
        let mut current = Some(location);
        let mut steps = 0;
        while let Some(key) = current {
            if key == ancestor {
                return true;
            }
            steps += 1;
            if steps > self.locations.len() {
                return false;
            }
            current = self
                .locations
                .get(key)
                .and_then(|facts| facts.parent.as_deref());
        }
        false
    }

    pub(crate) fn location_has_keyword(&self, location: &str, keyword: &str) -> Option<bool> {
        self.has_location(location).then(|| {
            rules::location_keyword_scope(location)
                .iter()
                .filter_map(|scope| self.locations.get(*scope))
                .any(|facts| facts.keywords.contains(keyword))
        })
    }

    pub(crate) fn location_has_ref_type(&self, location: &str, ref_type: &str) -> Option<bool> {
        self.has_location(location)
            .then(|| rules::location_has_ref_type(&self.references_of_type(location, ref_type)))
    }

    pub(crate) fn has_ref_type(&self, reference: &str, ref_type: &str) -> Option<bool> {
        let listed = self
            .ref_types
            .get(reference)
            .is_some_and(|types| types.contains(ref_type));
        (listed || self.known_reference(reference).is_some()).then_some(listed)
    }

    pub(crate) fn linked_to(
        &self,
        reference: &str,
        target: &str,
        keyword: Option<&str>,
    ) -> Option<bool> {
        let links = self.linked_refs.as_ref()?;
        Some(links.forward.get(reference).is_some_and(|links| {
            links.iter().any(|(link_keyword, link_target)| {
                rules::link_keyword_matches(link_keyword.as_deref(), keyword)
                    && link_target == target
            })
        }))
    }

    pub(crate) fn has_linked_refs(&self) -> bool {
        self.linked_refs.is_some()
    }

    /// The references a near-alias fill takes from `near`, in the order it tries them. Empty for
    /// a database without the linked reference table too: `has_linked_refs` tells the two apart.
    pub(crate) fn linked_candidates(
        &self,
        near: &str,
        direction: rules::LinkDirection,
    ) -> Vec<RefKey> {
        let Some(links) = self.linked_refs.as_ref() else {
            return Vec::new();
        };
        match direction {
            rules::LinkDirection::ToTargets => links
                .forward
                .get(near)
                .into_iter()
                .flatten()
                .map(|(_, target)| RefKey::new(target.as_str()))
                .collect(),
            rules::LinkDirection::FromSources => {
                rules::link_sources_order(links.backward.get(near).cloned().unwrap_or_default())
            }
        }
    }

    /// Answers an actor question with `query`; a known reference that is no actor answers
    /// `no_actor`, and a reference the facts do not hold (the player among them, whose traits come
    /// from character creation) is unknown.
    fn ask_actor(
        &self,
        reference: &str,
        no_actor: Option<bool>,
        query: impl FnOnce(&ActorBase) -> Option<bool>,
    ) -> Option<bool> {
        let placed = self.known_reference(reference)?;
        self.actor_bases.get(&placed.base).map_or(no_actor, query)
    }

    pub(crate) fn in_faction(&self, reference: &str, faction: &str) -> Option<bool> {
        self.ask_actor(reference, Some(false), |base| {
            base.factions
                .as_ref()
                .map(|factions| factions.contains(faction))
        })
    }

    pub(crate) fn has_voice_type(&self, reference: &str, voice_type: &str) -> Option<bool> {
        self.ask_actor(reference, Some(false), |base| {
            base.voice_type.as_deref().map(|own| own == voice_type)
        })
    }

    pub(crate) fn is_race(&self, reference: &str, race: &str) -> Option<bool> {
        self.ask_actor(reference, Some(false), |base| {
            base.race.as_deref().map(|own| own == race)
        })
    }

    pub(crate) fn is_female(&self, reference: &str) -> Option<bool> {
        self.ask_actor(reference, None, |base| base.female)
    }

    /// Only a keyword the NPC lists is certain: the keywords of the race are not in the data. The
    /// base of any other reference answers from the `form_keywords` table, when it exists.
    pub(crate) fn has_keyword(&self, reference: &str, keyword: &str) -> Option<bool> {
        let placed = self.known_reference(reference)?;
        match self.actor_bases.get(&placed.base) {
            Some(base) => base
                .keywords
                .as_ref()
                .filter(|keywords| keywords.contains(keyword))
                .map(|_| true),
            None => self.form_table_has_keyword(&placed.base, keyword),
        }
    }

    /// An item base answers when its record stores a keyword list; the list is then complete.
    /// Any other form answers from the `form_keywords` table, when it exists.
    pub(crate) fn form_has_keyword(&self, form: &str, keyword: &str) -> Option<bool> {
        match self.item_keywords.get(form) {
            Some(keywords) => Some(keywords.contains(keyword)),
            None => self.form_table_has_keyword(form, keyword),
        }
    }

    /// Without the table (the Papyrus branch's installer writes it) the question has no answer,
    /// and never "no".
    fn form_table_has_keyword(&self, form: &str, keyword: &str) -> Option<bool> {
        let Some(table) = &self.form_keywords else {
            static LOGGED: Once = Once::new();
            LOGGED.call_once(|| {
                tracing::warn!(
                    "quests: keyword conditions on non-NPC forms stay unanswered: the `form_keywords` table is missing from the database"
                );
            });
            return None;
        };
        Some(
            table
                .get(form)
                .is_some_and(|keywords| keywords.contains(keyword)),
        )
    }

    pub(crate) fn form_list(&self, form: &str) -> Option<&[String]> {
        self.form_lists.get(form).map(Vec::as_slice)
    }
}

/// The worldspace's persistent cell is left out: its grid position (0, 0) is a placeholder that
/// the real cell there also holds, and it never names the location the player stands in.
fn exterior_cells(cells: &[CellRow]) -> HashMap<String, HashMap<(i32, i32), String>> {
    let mut by_worldspace: HashMap<String, HashMap<(i32, i32), String>> = HashMap::new();
    for cell in cells
        .iter()
        .filter(|cell| !cell.interior && !cell.persistent)
    {
        if let (Some(worldspace), Some(grid)) = (&cell.worldspace, cell.grid) {
            by_worldspace
                .entry(worldspace.clone())
                .or_default()
                .insert(grid, cell.form_key.clone());
        }
    }
    by_worldspace
}

/// Every NPC's traits after its templates.
fn resolve_actor_bases(
    rows: &QuestWorldRows,
    npcs: &HashMap<&str, &NpcRow>,
) -> HashMap<String, ActorBase> {
    let slots: HashMap<(&str, u8), &str> = rows
        .npc_templates
        .iter()
        .flatten()
        .map(|slot| ((slot.npc.as_str(), slot.slot), slot.template.as_str()))
        .collect();
    let factions: Option<HashMap<&str, BTreeSet<String>>> =
        rows.npc_factions.as_ref().map(|memberships| {
            let mut by_npc: HashMap<&str, BTreeSet<String>> = HashMap::new();
            for membership in memberships {
                let entry = by_npc.entry(membership.npc.as_str()).or_default();
                if rules::faction_member(membership.rank) {
                    entry.insert(membership.faction.clone());
                }
            }
            by_npc
        });
    let source = |npc: &str, group: u8| template_source(npcs, &slots, npc, group);
    npcs.keys()
        .map(|npc| {
            let traits = source(npc, TEMPLATE_TRAITS);
            let base = ActorBase {
                race: traits.and_then(|row| row.race.clone()),
                voice_type: traits.and_then(|row| row.voice_type.clone()),
                female: traits
                    .and_then(|row| row.flags)
                    .map(|flags| flags & NPC_FEMALE != 0),
                factions: source(npc, TEMPLATE_FACTIONS).and_then(|row| {
                    factions.as_ref().map(|by_npc| {
                        by_npc
                            .get(row.form_key.as_str())
                            .cloned()
                            .unwrap_or_default()
                    })
                }),
                keywords: source(npc, TEMPLATE_KEYWORDS)
                    .and_then(|row| row.keywords.as_ref())
                    .map(|keywords| keywords.iter().cloned().collect()),
            };
            ((*npc).to_owned(), base)
        })
        .collect()
}

/// The NPC record a group of traits comes from after following the templates; `None` when the
/// chain ends in a leveled list, an unknown form, a loop, or the template data is missing.
fn template_source<'a>(
    npcs: &HashMap<&str, &'a NpcRow>,
    slots: &HashMap<(&str, u8), &str>,
    npc: &str,
    group: u8,
) -> Option<&'a NpcRow> {
    let mut seen: Vec<&str> = Vec::new();
    let mut current = *npcs.get(npc)?;
    loop {
        let flags = current.template_flags?;
        if flags & (1 << group) == 0 {
            return Some(current);
        }
        let Some(template) = rules::template_actor(
            slots.get(&(current.form_key.as_str(), group)).copied(),
            current.template.as_deref(),
        ) else {
            return Some(current);
        };
        if seen.len() >= MAX_TEMPLATE_DEPTH || seen.contains(&template) {
            return None;
        }
        seen.push(template);
        current = npcs.get(template)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::db::quest_world::{NpcFactionMembership, PlacedReferenceRow};
    use crate::assets::db::quests::LocationRefEntry;

    const ACTOR: &str = "000901:Test.esm";
    const OBJECT: &str = "000902:Test.esm";
    const NPC: &str = "000C01:Test.esm";
    const TEMPLATE: &str = "000C02:Test.esm";
    const LEVELED: &str = "000C03:Test.esm";
    const STATIC: &str = "000C04:Test.esm";
    const RACE: &str = "000C05:Test.esm";
    const VOICE: &str = "000C06:Test.esm";
    const FACTION: &str = "000C07:Test.esm";
    const KEYWORD: &str = "000C08:Test.esm";
    const CELL: &str = "000C09:Test.esm";
    const CELL_LOCATION: &str = "000A01:Test.esm";
    const LISTED_LOCATION: &str = "000A02:Test.esm";
    const WORLDSPACE: &str = "000A03:Test.esm";

    fn placed(key: &str, base: &str) -> PlacedReferenceRow {
        PlacedReferenceRow {
            form_key: key.into(),
            base: base.into(),
            cell: Some(CELL.into()),
            persistent: true,
            initially_hidden: false,
            record_flags: Some(0),
            position: Some([0.0; 3]),
        }
    }

    fn npc(key: &str, template: Option<&str>, template_flags: u32) -> NpcRow {
        NpcRow {
            form_key: key.into(),
            race: None,
            voice_type: None,
            flags: Some(0),
            template: template.map(Into::into),
            template_flags: Some(template_flags),
            keywords: Some(Vec::new()),
        }
    }

    fn facts(npcs: Vec<NpcRow>) -> WorldFacts {
        let rows = QuestWorldRows {
            references: vec![placed(ACTOR, NPC), placed(OBJECT, STATIC)],
            cells: vec![CellRow {
                form_key: CELL.into(),
                worldspace: None,
                interior: true,
                location: Some(CELL_LOCATION.into()),
                grid: None,
                persistent: false,
            }],
            npcs,
            npc_factions: Some(vec![NpcFactionMembership {
                npc: TEMPLATE.into(),
                faction: FACTION.into(),
                rank: 0,
            }]),
            ..QuestWorldRows::default()
        };
        WorldFacts::build(&rows, &QuestCatalog::default())
    }

    #[test]
    fn an_npc_that_uses_its_template_for_traits_and_factions_has_the_templates() {
        let template = NpcRow {
            race: Some(RACE.into()),
            voice_type: Some(VOICE.into()),
            flags: Some(NPC_FEMALE),
            ..npc(TEMPLATE, None, 0)
        };
        let uses = 1 << TEMPLATE_TRAITS | 1 << TEMPLATE_FACTIONS;
        let world = facts(vec![npc(NPC, Some(TEMPLATE), uses), template]);

        assert_eq!(world.is_race(ACTOR, RACE), Some(true));
        assert_eq!(world.has_voice_type(ACTOR, VOICE), Some(true));
        assert_eq!(world.is_female(ACTOR), Some(true));
        assert_eq!(world.in_faction(ACTOR, FACTION), Some(true));
    }

    #[test]
    fn a_template_that_is_no_npc_leaves_the_traits_it_gives_unknown() {
        let world = facts(vec![npc(NPC, Some(LEVELED), 1 << TEMPLATE_TRAITS)]);

        assert_eq!(world.is_race(ACTOR, RACE), None);
        assert_eq!(world.is_female(ACTOR), None);
        assert_eq!(world.in_faction(ACTOR, FACTION), Some(false));
    }

    #[test]
    fn without_template_data_every_trait_is_unknown() {
        let world = facts(vec![NpcRow {
            template_flags: None,
            race: Some(RACE.into()),
            ..npc(NPC, None, 0)
        }]);

        assert_eq!(world.is_race(ACTOR, RACE), None);
    }

    #[test]
    fn a_reference_that_is_no_actor_is_in_no_faction_and_its_sex_is_unknown() {
        let world = facts(vec![npc(NPC, None, 0)]);

        assert_eq!(world.in_faction(OBJECT, FACTION), Some(false));
        assert_eq!(world.is_female(OBJECT), None);
        assert_eq!(world.reference(OBJECT).unwrap().dead, None);
    }

    #[test]
    fn a_keyword_the_npc_lists_is_certain_and_one_it_does_not_is_unknown() {
        let world = facts(vec![NpcRow {
            keywords: Some(vec![KEYWORD.into()]),
            template_flags: Some(0),
            ..npc(NPC, None, 0)
        }]);

        assert_eq!(world.has_keyword(ACTOR, KEYWORD), Some(true));
        assert_eq!(world.has_keyword(ACTOR, FACTION), None);
    }

    #[test]
    fn a_location_list_places_its_reference_before_the_cell_does() {
        let rows = QuestWorldRows {
            references: vec![placed(ACTOR, NPC), placed(OBJECT, STATIC)],
            cells: vec![CellRow {
                form_key: CELL.into(),
                worldspace: None,
                interior: true,
                location: Some(CELL_LOCATION.into()),
                grid: None,
                persistent: false,
            }],
            ..QuestWorldRows::default()
        };
        let catalog = QuestCatalog {
            location_entries: HashMap::from([(
                LISTED_LOCATION.to_owned(),
                vec![LocationRefEntry {
                    list: LocationRefList::Persistent,
                    ord: 0,
                    is_actor: Some(false),
                    reference: Some(ACTOR.into()),
                    ref_type: None,
                    at_location: Some(CELL.into()),
                    grid: None,
                    actor_base: None,
                }],
            )]),
            ..QuestCatalog::default()
        };
        let world = WorldFacts::build(&rows, &catalog);

        assert_eq!(
            world.reference_location(ACTOR),
            ReferenceLocation::At(LISTED_LOCATION)
        );
        assert_eq!(
            world.reference_location(OBJECT),
            ReferenceLocation::At(CELL_LOCATION)
        );
        assert_eq!(
            world.reference_location(PLAYER_REF),
            ReferenceLocation::Unknown
        );
    }

    fn place(interior: Option<&str>, grid: (i32, i32)) -> PlayerPlace {
        PlayerPlace {
            worldspace: WORLDSPACE.into(),
            interior_cell: interior.map(Into::into),
            grid,
        }
    }

    fn exterior(form_key: &str, location: Option<&str>, grid: (i32, i32)) -> CellRow {
        CellRow {
            form_key: form_key.into(),
            worldspace: Some(WORLDSPACE.into()),
            interior: false,
            location: location.map(Into::into),
            grid: Some(grid),
            persistent: false,
        }
    }

    #[test]
    fn the_location_of_a_place_comes_from_its_interior_cell_or_its_exterior_grid_cell() {
        let rows = QuestWorldRows {
            cells: vec![
                CellRow {
                    form_key: CELL.into(),
                    worldspace: None,
                    interior: true,
                    location: Some(CELL_LOCATION.into()),
                    grid: None,
                    persistent: false,
                },
                exterior("000C01:Test.esm", Some(LISTED_LOCATION), (4, -2)),
                exterior("000C02:Test.esm", None, (4, -1)),
            ],
            ..QuestWorldRows::default()
        };
        let world = WorldFacts::build(&rows, &QuestCatalog::default());

        assert_eq!(
            world.location_at(&place(Some(CELL), (0, 0))),
            Some(CELL_LOCATION)
        );
        assert_eq!(
            world.location_at(&place(None, (4, -2))),
            Some(LISTED_LOCATION)
        );
        assert_eq!(
            world.location_at(&place(None, (4, -1))),
            None,
            "no location"
        );
        assert_eq!(
            world.location_at(&place(None, (9, 9))),
            None,
            "no such cell"
        );
        assert_eq!(
            world.location_at(&PlayerPlace {
                worldspace: "000A99:Test.esm".into(),
                ..place(None, (4, -2))
            }),
            None,
            "another worldspace"
        );
    }

    #[test]
    fn the_player_is_where_the_engine_last_reported_and_nowhere_when_that_has_no_location() {
        let mut world = WorldFacts::default();

        world.set_player_location(Some(CELL_LOCATION));
        assert_eq!(
            world.reference_location(PLAYER_REF),
            ReferenceLocation::At(CELL_LOCATION)
        );

        world.set_player_location(None);
        assert_eq!(
            world.reference_location(PLAYER_REF),
            ReferenceLocation::Nowhere
        );
    }

    #[test]
    fn an_item_answers_a_keyword_only_when_its_record_stores_a_keyword_list() {
        let rows = QuestWorldRows {
            item_keywords: HashMap::from([
                (OBJECT.to_owned(), vec![KEYWORD.to_owned()]),
                (STATIC.to_owned(), Vec::new()),
            ]),
            ..QuestWorldRows::default()
        };
        let world = WorldFacts::build(&rows, &QuestCatalog::default());

        assert_eq!(world.form_has_keyword(OBJECT, KEYWORD), Some(true));
        assert_eq!(world.form_has_keyword(OBJECT, RACE), Some(false));
        assert_eq!(world.form_has_keyword(STATIC, KEYWORD), Some(false));
        assert_eq!(world.form_has_keyword(LEVELED, KEYWORD), None);
    }

    #[test]
    fn a_non_npc_base_answers_a_keyword_from_the_form_keywords_table_and_never_false_without_it() {
        let references = vec![placed(ACTOR, NPC), placed(OBJECT, STATIC)];
        let with_table = QuestWorldRows {
            references: references.clone(),
            npcs: vec![npc(NPC, None, 0)],
            form_keywords: Some(HashMap::from([(
                STATIC.to_owned(),
                vec![KEYWORD.to_owned()],
            )])),
            ..QuestWorldRows::default()
        };
        let without_table = QuestWorldRows {
            form_keywords: None,
            ..with_table.clone()
        };
        let with_table = WorldFacts::build(&with_table, &QuestCatalog::default());
        let without_table = WorldFacts::build(&without_table, &QuestCatalog::default());

        assert_eq!(with_table.has_keyword(OBJECT, KEYWORD), Some(true));
        assert_eq!(with_table.has_keyword(OBJECT, RACE), Some(false));
        assert_eq!(with_table.form_has_keyword(LEVELED, KEYWORD), Some(false));
        assert_eq!(without_table.has_keyword(OBJECT, KEYWORD), None);
        assert_eq!(without_table.form_has_keyword(LEVELED, KEYWORD), None);
    }

    #[test]
    fn the_persistent_cell_of_a_worldspace_does_not_hide_the_real_cell_at_its_grid_position() {
        let persistent = CellRow {
            persistent: true,
            ..exterior("000C0F:Test.esm", None, (0, 0))
        };
        for cells in [
            vec![
                exterior("000C01:Test.esm", Some(LISTED_LOCATION), (0, 0)),
                persistent.clone(),
            ],
            vec![
                persistent,
                exterior("000C01:Test.esm", Some(LISTED_LOCATION), (0, 0)),
            ],
        ] {
            let rows = QuestWorldRows {
                cells,
                ..QuestWorldRows::default()
            };
            let world = WorldFacts::build(&rows, &QuestCatalog::default());

            assert_eq!(
                world.location_at(&place(None, (0, 0))),
                Some(LISTED_LOCATION)
            );
        }
    }

    const PERSISTENT_CELL: &str = "000C0F:Test.esm";
    const GRID_CELL: &str = "000C10:Test.esm";
    const OTHER_GRID_CELL: &str = "000C11:Test.esm";

    fn persistent_cell() -> CellRow {
        CellRow {
            persistent: true,
            ..exterior(PERSISTENT_CELL, None, (0, 0))
        }
    }

    fn reference_at(cell: &str, position: [f64; 3]) -> PlacedReferenceRow {
        PlacedReferenceRow {
            cell: Some(cell.into()),
            position: Some(position),
            ..placed(OBJECT, STATIC)
        }
    }

    fn world_with(reference: PlacedReferenceRow, cells: Vec<CellRow>) -> WorldFacts {
        let rows = QuestWorldRows {
            references: vec![reference],
            cells,
            ..QuestWorldRows::default()
        };
        WorldFacts::build(&rows, &QuestCatalog::default())
    }

    #[test]
    fn a_reference_in_the_persistent_cell_takes_the_location_of_the_grid_cell_it_stands_in() {
        let cells = vec![
            persistent_cell(),
            exterior(GRID_CELL, Some(CELL_LOCATION), (2, -1)),
            exterior(OTHER_GRID_CELL, Some(LISTED_LOCATION), (2, 0)),
        ];
        // x 8192 to 12287 is grid column 2; y -4096 to -1 is grid row -1.
        let reference = reference_at(PERSISTENT_CELL, [9000.0, -1.0, 0.0]);

        assert_eq!(
            world_with(reference, cells).reference_location(OBJECT),
            ReferenceLocation::At(CELL_LOCATION)
        );
    }

    #[test]
    fn a_reference_in_the_persistent_cell_on_a_grid_cell_without_a_location_has_none() {
        let cells = vec![persistent_cell(), exterior(GRID_CELL, None, (0, 0))];
        let reference = reference_at(PERSISTENT_CELL, [10.0, 10.0, 0.0]);

        assert_eq!(
            world_with(reference, cells).reference_location(OBJECT),
            ReferenceLocation::Nowhere
        );
    }

    #[test]
    fn a_reference_in_an_interior_cell_keeps_the_location_of_that_cell_wherever_it_stands() {
        let cells = vec![
            CellRow {
                form_key: CELL.into(),
                worldspace: None,
                interior: true,
                location: Some(CELL_LOCATION.into()),
                grid: None,
                persistent: false,
            },
            exterior(GRID_CELL, Some(LISTED_LOCATION), (2, 2)),
        ];
        let reference = reference_at(CELL, [9000.0, 9000.0, 0.0]);

        assert_eq!(
            world_with(reference, cells).reference_location(OBJECT),
            ReferenceLocation::At(CELL_LOCATION)
        );
    }
}
