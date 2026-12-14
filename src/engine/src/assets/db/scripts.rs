//! The script data of placed references: the scripts attached to them (their base form's merged
//! with their own), their linked references and the enable-parent children of references.

use std::collections::HashMap;

use rusqlite::{params_from_iter, Connection};

use super::rows::{placeholders, KEYS_PER_QUERY};
use crate::papyrus::{parse_properties, PropertyInput};

/// The attachment flag of a script entry the record marks inherited from its base form.
const INHERITED_FLAG: i64 = 1;
/// The attachment flag of a script entry the record marks removed.
const REMOVED_FLAG: i64 = 2;

/// One script attached to a reference, with the property values it starts with.
#[derive(Debug, Clone, PartialEq)]
pub struct AttachedScript {
    /// As the record writes it, namespaces separated by `:`.
    pub name: String,
    pub properties: Vec<PropertyInput>,
}

impl AttachedScript {
    /// The property values the reference gives `script` (case-insensitive) among its
    /// `attached` scripts; `None` when it does not carry the script. The input of
    /// [`crate::papyrus::ScriptVm::script_variable`].
    pub fn properties_of<'a>(attached: &'a [Self], script: &str) -> Option<&'a [PropertyInput]> {
        attached
            .iter()
            .find(|attached| attached.name.eq_ignore_ascii_case(script))
            .map(|attached| attached.properties.as_slice())
    }
}

/// One linked reference (XLKR) of a placed reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkedRef {
    /// `None` for the link without a keyword.
    pub keyword: Option<String>,
    pub target: String,
    /// The `placed_objects.object_type` of the target; `None` when the target is no kept
    /// placed reference.
    pub target_object_type: Option<String>,
}

/// A reference whose enable state follows a parent (XESP).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnableChild {
    pub child: String,
    /// The child is enabled while the parent is disabled, and the other way round.
    pub opposite: bool,
}

/// Every enable-parent relation of the database, by parent.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct EnableChildren {
    by_parent: HashMap<String, Vec<EnableChild>>,
}

impl EnableChildren {
    /// The references whose enable parent is `parent`, in database order.
    pub fn of(&self, parent: &str) -> &[EnableChild] {
        self.by_parent.get(parent).map_or(&[], Vec::as_slice)
    }
}

/// From `(parent, child)` relations, kept in order per parent.
impl FromIterator<(String, EnableChild)> for EnableChildren {
    fn from_iter<I: IntoIterator<Item = (String, EnableChild)>>(relations: I) -> Self {
        let mut by_parent: HashMap<String, Vec<EnableChild>> = HashMap::new();
        for (parent, child) in relations {
            by_parent.entry(parent).or_default().push(child);
        }
        Self { by_parent }
    }
}

/// A placed reference and its base form, the owners of the scripts it carries.
#[derive(Debug, Clone, Copy)]
pub struct ScriptOwner<'a> {
    pub reference: &'a str,
    pub base: &'a str,
}

/// One `script_attachments` row of a `ref` or `base` owner.
#[derive(Debug, Clone, PartialEq)]
struct AttachmentRow {
    script: String,
    flags: i64,
    properties: Vec<PropertyInput>,
}

impl AttachmentRow {
    fn is_removed(&self) -> bool {
        self.flags & REMOVED_FLAG != 0
    }
}

fn read_properties(owner: &str, script: &str, properties_json: &str) -> Vec<PropertyInput> {
    parse_properties(properties_json).unwrap_or_else(|error| {
        tracing::warn!(
            target: crate::papyrus::LOG_TARGET,
            "the properties of {script} on {owner} cannot be read, it starts without them: {error}"
        );
        Vec::new()
    })
}

/// One `script_attachments` row of a quest, alias or fragment owner, not removed.
#[derive(Debug, Clone, PartialEq)]
pub struct QuestAttachment {
    pub owner: String,
    /// `quest`, `alias` or `fragment`.
    pub kind: String,
    /// The quest alias id of an `alias` row; `None` otherwise.
    pub alias_id: Option<i64>,
    /// As the record writes it, namespaces separated by `:`.
    pub script: String,
    pub properties: Vec<PropertyInput>,
}

/// One `script_fragments` row: a fragment function of a quest stage, perk, terminal, package,
/// scene or info.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptFragment {
    pub owner: String,
    /// The fragment kind, such as `quest_stage` or `scene_phase`.
    pub kind: String,
    pub stage: Option<i64>,
    pub stage_index: Option<i64>,
    pub fragment_index: Option<i64>,
    pub flags: Option<i64>,
    pub script: String,
    pub function: String,
}

/// Every quest, alias and fragment attachment not removed, by owner, kind, alias and record order.
pub(super) fn quest_attachments(conn: &Connection) -> anyhow::Result<Vec<QuestAttachment>> {
    let mut statement = conn.prepare(
        "SELECT owner_form_key, owner_kind, alias_id, script_name, properties
         FROM script_attachments
         WHERE owner_kind IN ('quest', 'alias', 'fragment') AND (flags & ?1) = 0
         ORDER BY owner_form_key, owner_kind, alias_id, ord",
    )?;
    let mut rows = statement.query([REMOVED_FLAG])?;
    let mut attachments = Vec::new();
    while let Some(row) = rows.next()? {
        let owner: String = row.get(0)?;
        let script: String = row.get(3)?;
        let properties = read_properties(&owner, &script, &row.get::<_, String>(4)?);
        attachments.push(QuestAttachment {
            owner,
            kind: row.get(1)?,
            alias_id: row.get(2)?,
            script,
            properties,
        });
    }
    Ok(attachments)
}

/// Every `script_fragments` row, by owner in record order.
pub(super) fn script_fragments(conn: &Connection) -> anyhow::Result<Vec<ScriptFragment>> {
    let mut statement = conn.prepare(
        "SELECT owner_form_key, kind, stage, stage_index, fragment_index, flags, script_name, function_name
         FROM script_fragments
         ORDER BY owner_form_key, ord",
    )?;
    let mut rows = statement.query([])?;
    let mut fragments = Vec::new();
    while let Some(row) = rows.next()? {
        fragments.push(ScriptFragment {
            owner: row.get(0)?,
            kind: row.get(1)?,
            stage: row.get(2)?,
            stage_index: row.get(3)?,
            fragment_index: row.get(4)?,
            flags: row.get(5)?,
            script: row.get(6)?,
            function: row.get(7)?,
        });
    }
    Ok(fragments)
}

/// The scripts of every owner that carries any, by reference key. A reference without scripts,
/// own or inherited from its base, is absent.
pub(super) fn ref_scripts(
    conn: &Connection,
    owners: &[ScriptOwner<'_>],
) -> anyhow::Result<HashMap<String, Vec<AttachedScript>>> {
    let mut keys: Vec<&str> = owners
        .iter()
        .flat_map(|owner| [owner.reference, owner.base])
        .collect();
    keys.sort_unstable();
    keys.dedup();
    let mut own: HashMap<String, Vec<AttachmentRow>> = HashMap::new();
    let mut of_base: HashMap<String, Vec<AttachmentRow>> = HashMap::new();
    for chunk in keys.chunks(KEYS_PER_QUERY) {
        let sql = format!(
            "SELECT owner_form_key, owner_kind, script_name, flags, properties
             FROM script_attachments
             WHERE owner_kind IN ('ref', 'base') AND owner_form_key IN ({})
             ORDER BY owner_form_key, ord",
            placeholders(chunk.len())
        );
        let mut statement = conn.prepare(&sql)?;
        let mut rows = statement.query(params_from_iter(chunk.iter()))?;
        while let Some(row) = rows.next()? {
            let owner: String = row.get(0)?;
            let kind: String = row.get(1)?;
            let script: String = row.get(2)?;
            let properties = read_properties(&owner, &script, &row.get::<_, String>(4)?);
            let attachment = AttachmentRow {
                script,
                flags: row.get(3)?,
                properties,
            };
            let map = if kind == "ref" {
                &mut own
            } else {
                &mut of_base
            };
            map.entry(owner).or_default().push(attachment);
        }
    }
    let mut scripts = HashMap::new();
    for owner in owners {
        let base_rows: &[AttachmentRow] = of_base.get(owner.base).map_or(&[], Vec::as_slice);
        let own_rows: &[AttachmentRow] = own.get(owner.reference).map_or(&[], Vec::as_slice);
        report_orphan_inherited(owner.reference, base_rows, own_rows);
        let merged = merge_attachments(base_rows, own_rows);
        if !merged.is_empty() {
            scripts.insert(owner.reference.to_owned(), merged);
        }
    }
    Ok(scripts)
}

/// A reference entry flagged inherited whose base form has no such script (41 rows of templated
/// actors in the game's data, whose scripts come from their template): attached like an own
/// script, noted once at debug level.
fn report_orphan_inherited(reference: &str, base: &[AttachmentRow], own: &[AttachmentRow]) {
    let orphan = own.iter().find(|row| {
        row.flags & INHERITED_FLAG != 0
            && !base
                .iter()
                .any(|base_row| base_row.script.eq_ignore_ascii_case(&row.script))
    });
    if let Some(row) = orphan {
        crate::utils::debug_once("papyrus-orphan-inherited", || {
            format!(
                "{reference} flags {} inherited, but its base form has no such script (first of such rows; templated actors); it is attached as the reference's own",
                row.script
            )
        });
    }
}

/// The scripts of a reference from its base form's and its own attachment rows.
///
/// ASSUMED: the base form's scripts come first in their order, then the reference's own. A script
/// both name (case-insensitive) is one instance, at the base's position, whose properties are the
/// base's overridden per property name (case-insensitive) by the reference's. A reference entry
/// flagged removed takes the script away, the base's too.
fn merge_attachments(base: &[AttachmentRow], own: &[AttachmentRow]) -> Vec<AttachedScript> {
    let mut merged: Vec<AttachedScript> = Vec::new();
    let mut removed: Vec<&str> = Vec::new();
    for row in base.iter().chain(own) {
        if row.is_removed() {
            removed.push(&row.script);
            continue;
        }
        match merged
            .iter_mut()
            .find(|script| script.name.eq_ignore_ascii_case(&row.script))
        {
            Some(script) => override_properties(&mut script.properties, &row.properties),
            None => merged.push(AttachedScript {
                name: row.script.clone(),
                properties: row.properties.clone(),
            }),
        }
    }
    merged.retain(|script| {
        !removed
            .iter()
            .any(|name| name.eq_ignore_ascii_case(&script.name))
    });
    merged
}

fn override_properties(properties: &mut Vec<PropertyInput>, overrides: &[PropertyInput]) {
    for value in overrides {
        match properties
            .iter_mut()
            .find(|property| property.name.eq_ignore_ascii_case(&value.name))
        {
            Some(property) => property.value = value.value.clone(),
            None => properties.push(value.clone()),
        }
    }
}

/// The linked references of `refs`, in link order, by reference; a reference without links is
/// absent. The one reader of `placed_linked_refs`.
pub(super) fn linked_refs(
    conn: &Connection,
    refs: &[&str],
) -> anyhow::Result<HashMap<String, Vec<LinkedRef>>> {
    let mut links: HashMap<String, Vec<LinkedRef>> = HashMap::new();
    for chunk in refs.chunks(KEYS_PER_QUERY) {
        let sql = format!(
            "SELECT l.ref, l.keyword, l.target, t.object_type
             FROM placed_linked_refs l
             LEFT JOIN placed_objects t ON t.form_key = l.target
             WHERE l.ref IN ({})
             ORDER BY l.ref, l.ord",
            placeholders(chunk.len())
        );
        let mut statement = conn.prepare(&sql)?;
        let mut rows = statement.query(params_from_iter(chunk.iter()))?;
        while let Some(row) = rows.next()? {
            links.entry(row.get(0)?).or_default().push(LinkedRef {
                keyword: row.get(1)?,
                target: row.get(2)?,
                target_object_type: row.get(3)?,
            });
        }
    }
    Ok(links)
}

/// The record type of every form of `forms` in `records`, by form key; unknown forms are absent.
pub(super) fn record_types(
    conn: &Connection,
    forms: &[&str],
) -> anyhow::Result<HashMap<String, String>> {
    let mut types = HashMap::new();
    for chunk in forms.chunks(KEYS_PER_QUERY) {
        let sql = format!(
            "SELECT form_key, record_type FROM records WHERE form_key IN ({})",
            placeholders(chunk.len())
        );
        let mut statement = conn.prepare(&sql)?;
        let mut rows = statement.query(params_from_iter(chunk.iter()))?;
        while let Some(row) = rows.next()? {
            types.insert(row.get(0)?, row.get(1)?);
        }
    }
    Ok(types)
}

/// Every reference with an enable parent, by parent.
pub(super) fn enable_children(conn: &Connection) -> anyhow::Result<EnableChildren> {
    let mut statement = conn.prepare(
        "SELECT enable_parent, form_key, enable_parent_opposite
         FROM placed_objects
         WHERE enable_parent IS NOT NULL
         ORDER BY rowid",
    )?;
    let mut rows = statement.query([])?;
    let mut relations = Vec::new();
    while let Some(row) = rows.next()? {
        relations.push((
            row.get(0)?,
            EnableChild {
                child: row.get(1)?,
                opposite: row.get(2)?,
            },
        ));
    }
    Ok(relations.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::db::test_support::{database_with, installed_database};
    use crate::papyrus::PropertyValue;

    fn int(name: &str, value: i32) -> PropertyInput {
        PropertyInput {
            name: name.to_owned(),
            value: PropertyValue::Int(value),
        }
    }

    fn script(name: &str, properties: Vec<PropertyInput>) -> AttachedScript {
        AttachedScript {
            name: name.to_owned(),
            properties,
        }
    }

    #[test]
    fn the_properties_of_a_carried_script_are_found_by_name_in_any_case() {
        let attached = [
            script("Other", vec![]),
            script("WorkshopNPCScript", vec![int("bIsGuard", 1)]),
        ];

        assert_eq!(
            AttachedScript::properties_of(&attached, "workshopnpcscript"),
            Some([int("bIsGuard", 1)].as_slice())
        );
        assert_eq!(AttachedScript::properties_of(&attached, "Missing"), None);
    }

    const ATTACHMENTS: &str = r#"
        INSERT INTO script_attachments VALUES
          ('BASE', 'base', NULL, 0, 'Shared', 0,
           '[{"name": "A", "flags": 1, "type": "int", "value": 1}, {"name": "B", "flags": 1, "type": "int", "value": 2}]'),
          ('BASE', 'base', NULL, 1, 'BaseOnly', 0, '[]'),
          ('REF', 'ref', NULL, 0, 'Own', 0, '[]'),
          ('REF', 'ref', NULL, 1, 'shared', 1,
           '[{"name": "b", "flags": 1, "type": "int", "value": 20}, {"name": "C", "flags": 1, "type": "int", "value": 3}]'),
          ('QUEST', 'quest', NULL, 0, 'QuestScript', 0, '[]');
    "#;

    fn scripts_of(
        statements: &str,
        owners: &[ScriptOwner<'_>],
    ) -> HashMap<String, Vec<AttachedScript>> {
        let db = database_with(statements);
        db.get_ref_scripts(owners).unwrap()
    }

    #[test]
    fn base_scripts_come_first_and_a_repeated_script_is_one_instance_with_overridden_properties() {
        let scripts = scripts_of(
            ATTACHMENTS,
            &[ScriptOwner {
                reference: "REF",
                base: "BASE",
            }],
        );

        assert_eq!(
            scripts["REF"],
            [
                script("Shared", vec![int("A", 1), int("B", 20), int("C", 3)]),
                script("BaseOnly", vec![]),
                script("Own", vec![]),
            ]
        );
    }

    #[test]
    fn references_without_scripts_are_absent_and_quest_scripts_never_attach() {
        let scripts = scripts_of(
            ATTACHMENTS,
            &[
                ScriptOwner {
                    reference: "PLAIN",
                    base: "NOBASE",
                },
                ScriptOwner {
                    reference: "OTHER",
                    base: "QUEST",
                },
            ],
        );

        assert!(scripts.is_empty(), "{scripts:?}");
    }

    #[test]
    fn a_reference_entry_flagged_removed_takes_the_base_script_away() {
        let scripts = scripts_of(
            "INSERT INTO script_attachments VALUES
                 ('BASE', 'base', NULL, 0, 'Gone', 0, '[]'),
                 ('BASE', 'base', NULL, 1, 'Kept', 0, '[]'),
                 ('REF', 'ref', NULL, 0, 'GONE', 3, '[]');",
            &[ScriptOwner {
                reference: "REF",
                base: "BASE",
            }],
        );

        assert_eq!(scripts["REF"], [script("Kept", vec![])]);
    }

    #[test]
    fn an_entry_flagged_inherited_whose_base_lacks_the_script_still_attaches() {
        let scripts = scripts_of(
            "INSERT INTO script_attachments VALUES ('REF', 'ref', NULL, 0, 'FromTemplate', 1, '[]');",
            &[ScriptOwner {
                reference: "REF",
                base: "BASE",
            }],
        );

        assert_eq!(scripts["REF"], [script("FromTemplate", vec![])]);
    }

    #[test]
    fn unreadable_properties_leave_the_script_attached_without_them() {
        let scripts = scripts_of(
            "INSERT INTO script_attachments VALUES ('REF', 'ref', NULL, 0, 'S', 0, 'not json');",
            &[ScriptOwner {
                reference: "REF",
                base: "BASE",
            }],
        );

        assert_eq!(scripts["REF"], [script("S", vec![])]);
    }

    #[test]
    fn linked_refs_come_in_link_order_with_the_target_type() {
        let db = database_with(
            "INSERT INTO placed_linked_refs VALUES
               ('R', 5, 'KW', 'NPC'), ('R', 0, NULL, 'THING'), ('S', 0, NULL, 'GONE');
             INSERT INTO placed_objects (form_key, base_object, object_type) VALUES
               ('NPC', 'B', 'PlacedNpcBinaryOverlay'), ('THING', 'B', 'PlacedObjectBinaryOverlay');",
        );

        let links = db.get_linked_refs(&["R", "S", "NONE"]).unwrap();

        assert_eq!(
            links["R"],
            [
                LinkedRef {
                    keyword: None,
                    target: "THING".into(),
                    target_object_type: Some("PlacedObjectBinaryOverlay".into()),
                },
                LinkedRef {
                    keyword: Some("KW".into()),
                    target: "NPC".into(),
                    target_object_type: Some("PlacedNpcBinaryOverlay".into()),
                },
            ]
        );
        assert_eq!(links["S"][0].target_object_type, None);
        assert!(!links.contains_key("NONE"));
    }

    #[test]
    fn enable_children_are_grouped_by_parent_with_the_opposite_flag() {
        let db = database_with(
            "INSERT INTO placed_objects (form_key, base_object, object_type, enable_parent, enable_parent_opposite) VALUES
               ('A', 'B', 'T', 'P', 0), ('C', 'B', 'T', 'P', 1), ('D', 'B', 'T', NULL, 0);",
        );

        let children = db.get_enable_children().unwrap();

        assert_eq!(
            children.of("P"),
            [
                EnableChild {
                    child: "A".into(),
                    opposite: false
                },
                EnableChild {
                    child: "C".into(),
                    opposite: true
                },
            ]
        );
        assert_eq!(children.of("D"), []);
        assert_eq!(children.of("A"), []);
    }

    #[test]
    fn record_types_come_by_form_key_and_unknown_forms_are_absent() {
        let db = database_with(
            "INSERT INTO records (form_key, record_type, source_plugin) VALUES
               ('A', 'ACTI', 'T.esm'), ('W', 'WEAP', 'T.esm');",
        );

        let types = db.get_record_types(&["A", "W", "NONE"]).unwrap();

        assert_eq!(
            types,
            HashMap::from([("A".into(), "ACTI".into()), ("W".into(), "WEAP".into())])
        );
    }

    const QUEST_ROWS: &str = r#"
        INSERT INTO script_attachments VALUES
          ('QUEST', 'quest', NULL, 0, 'QuestScript', 0,
           '[{"name": "A", "flags": 1, "type": "int", "value": 4}]'),
          ('QUEST', 'alias', 7, 0, 'AliasScript', 0, '[]'),
          ('FRAG', 'fragment', NULL, 0, 'FragmentScript', 0, '[]'),
          ('QUEST', 'quest', NULL, 1, 'RemovedScript', 2, '[]'),
          ('REF', 'ref', NULL, 0, 'RefScript', 0, '[]'),
          ('BASE', 'base', NULL, 0, 'BaseScript', 0, '[]');
    "#;

    #[test]
    fn quest_alias_and_fragment_attachments_come_with_their_alias_id_and_removed_rows_are_left_out()
    {
        let db = database_with(QUEST_ROWS);

        assert_eq!(
            db.get_quest_attachments().unwrap(),
            [
                QuestAttachment {
                    owner: "FRAG".into(),
                    kind: "fragment".into(),
                    alias_id: None,
                    script: "FragmentScript".into(),
                    properties: vec![],
                },
                QuestAttachment {
                    owner: "QUEST".into(),
                    kind: "alias".into(),
                    alias_id: Some(7),
                    script: "AliasScript".into(),
                    properties: vec![],
                },
                QuestAttachment {
                    owner: "QUEST".into(),
                    kind: "quest".into(),
                    alias_id: None,
                    script: "QuestScript".into(),
                    properties: vec![int("A", 4)],
                },
            ]
        );
    }

    #[test]
    fn script_fragments_of_two_kinds_come_with_their_indexes_and_functions() {
        let db = database_with(
            "INSERT INTO script_fragments VALUES
               ('QUEST', 'quest_stage', 0, 10, 2, NULL, NULL, 'QF_Q_1', 'Fragment_0'),
               ('QUEST', 'scene_phase', 1, NULL, NULL, 3, 1, 'SF_Q', 'Phase_3');",
        );

        assert_eq!(
            db.get_script_fragments().unwrap(),
            [
                ScriptFragment {
                    owner: "QUEST".into(),
                    kind: "quest_stage".into(),
                    stage: Some(10),
                    stage_index: Some(2),
                    fragment_index: None,
                    flags: None,
                    script: "QF_Q_1".into(),
                    function: "Fragment_0".into(),
                },
                ScriptFragment {
                    owner: "QUEST".into(),
                    kind: "scene_phase".into(),
                    stage: None,
                    stage_index: None,
                    fragment_index: Some(3),
                    flags: Some(1),
                    script: "SF_Q".into(),
                    function: "Phase_3".into(),
                },
            ]
        );
    }

    #[test]
    #[ignore = "needs a converted installation with assets/data/data.db (OPENFO4_INSTALL_DIR)"]
    fn real_install_the_quest_alias_and_fragment_scripts_and_the_fragment_table_are_read() {
        let db = installed_database();
        let attachments = db.get_quest_attachments().unwrap();
        let count_kind = |kind: &str| attachments.iter().filter(|a| a.kind == kind).count();
        let fragments = db.get_script_fragments().unwrap();
        let quest_stage = fragments.iter().filter(|f| f.kind == "quest_stage").count();

        assert_eq!(
            (
                count_kind("quest"),
                count_kind("alias"),
                count_kind("fragment")
            ),
            (917, 2894, 3533),
            "quest, alias and fragment attachment counts"
        );
        assert_eq!(
            (fragments.len(), quest_stage),
            (10565, 7150),
            "script_fragments count and quest_stage count"
        );
    }

    #[test]
    fn many_references_are_read_across_several_queries() {
        let refs: Vec<String> = (0..KEYS_PER_QUERY + 3).map(|i| format!("R{i}")).collect();
        let inserts: Vec<String> = refs
            .iter()
            .map(|r| format!("('{r}', 0, NULL, 'T')"))
            .collect();
        let db = database_with(&format!(
            "INSERT INTO placed_linked_refs VALUES {};",
            inserts.join(", ")
        ));
        let keys: Vec<&str> = refs.iter().map(String::as_str).collect();

        assert_eq!(db.get_linked_refs(&keys).unwrap().len(), refs.len());
    }

    #[test]
    fn without_the_script_tables_no_reference_has_scripts_or_links() {
        let db = database_with(
            "DROP TABLE script_attachments; DROP TABLE script_fragments;
             DROP TABLE placed_linked_refs; DROP TABLE form_keywords;",
        );

        assert!(!db.scripts_available());
        let owners = [ScriptOwner {
            reference: "R",
            base: "B",
        }];
        assert!(db.get_ref_scripts(&owners).unwrap().is_empty());
        assert!(db.get_linked_refs(&["R"]).unwrap().is_empty());
        assert_eq!(db.get_quest_attachments().unwrap(), []);
        assert_eq!(db.get_script_fragments().unwrap(), []);
    }

    #[test]
    fn the_tables_the_scripts_installer_group_writes_satisfy_the_quest_linked_reference_check() {
        const SCHEMA: &str = include_str!("../../../../installer/file_converters/esm_schema.sql");
        let scripts_section = &SCHEMA[SCHEMA
            .find("-- SCRIPTS")
            .expect("the schema has a SCRIPTS section")..];
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(scripts_section).unwrap();

        let schema = crate::assets::db::schema::DbSchema::detect(&conn).unwrap();

        assert!(schema.placed_linked_refs_table_present);
        assert!(schema.script_tables_present);
    }
}
