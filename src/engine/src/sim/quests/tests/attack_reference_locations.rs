//! Attacks on the location of a reference in a worldspace persistent cell: the grid maths on
//! negative and exact-multiple positions, the worldspace the grid cell is looked up in, the
//! placeholder grid position of the persistent cell, and the precedence of a listed location.

use std::collections::HashMap;

use crate::assets::db::quest_world::{CellRow, PlacedReferenceRow, QuestWorldRows};
use crate::assets::db::quests::{LocationRefEntry, LocationRefList, QuestCatalog};
use crate::sim::quests::rules::{CellKind, grid_cell_at, location_cell_of_reference};
use crate::sim::quests::world_facts::{ReferenceLocation, WorldFacts};

const REFERENCE: &str = "000001:Test.esm";
const BASE: &str = "000002:Test.esm";
const WORLDSPACE: &str = "000F93:Test.esm";
const OTHER_WORLDSPACE: &str = "000F94:Test.esm";

fn cell(form_key: &str, worldspace: &str, grid: (i32, i32), location: Option<&str>) -> CellRow {
    CellRow {
        form_key: form_key.into(),
        worldspace: Some(worldspace.into()),
        interior: false,
        location: location.map(Into::into),
        grid: Some(grid),
        persistent: false,
    }
}

fn persistent(form_key: &str, worldspace: &str, location: Option<&str>) -> CellRow {
    CellRow {
        persistent: true,
        ..cell(form_key, worldspace, (0, 0), location)
    }
}

fn reference_in(cell: &str, position: [f64; 3]) -> PlacedReferenceRow {
    PlacedReferenceRow {
        form_key: REFERENCE.into(),
        base: BASE.into(),
        cell: Some(cell.into()),
        persistent: true,
        initially_hidden: false,
        record_flags: None,
        position: Some(position),
    }
}

/// The location of the one reference, `None` when it is nowhere.
fn location_of(position: [f64; 3], cells: Vec<CellRow>, catalog: &QuestCatalog) -> Option<String> {
    let rows = QuestWorldRows {
        references: vec![reference_in("000C00:Test.esm", position)],
        cells,
        ..QuestWorldRows::default()
    };
    let world = WorldFacts::build(&rows, catalog);
    match world.reference_location(REFERENCE) {
        ReferenceLocation::At(location) => Some(location.to_owned()),
        ReferenceLocation::Nowhere => None,
        ReferenceLocation::Unknown => panic!("the reference is placed, so its location is known"),
    }
}

#[test]
fn the_grid_cell_floors_negative_positions_and_changes_exactly_at_a_multiple_of_4096() {
    let cases: [([f64; 3], (i32, i32)); 12] = [
        ([0.0, 0.0, 0.0], (0, 0)),
        ([-0.0, -0.0, 0.0], (0, 0)),
        ([4095.999, 4095.999, 0.0], (0, 0)),
        ([4096.0, 4096.0, 0.0], (1, 1)),
        ([-0.001, -0.001, 0.0], (-1, -1)),
        ([-1.0, -4095.0, 0.0], (-1, -1)),
        ([-4096.0, -4096.0, 0.0], (-1, -1)),
        ([-4096.001, -4097.0, 0.0], (-2, -2)),
        ([-8192.0, 8192.0, 0.0], (-2, 2)),
        ([8191.0, -8193.0, 0.0], (1, -3)),
        ([-1.0, 1.0, 0.0], (-1, 0)),
        ([1.0, -1.0, 0.0], (0, -1)),
    ];
    for (position, grid) in cases {
        assert_eq!(grid_cell_at(position), grid, "{position:?}");
    }
}

#[test]
fn the_z_coordinate_does_not_move_the_grid_cell() {
    assert_eq!(grid_cell_at([10.0, 10.0, -1.0e9]), (0, 0));
    assert_eq!(grid_cell_at([10.0, 10.0, 1.0e9]), (0, 0));
}

#[test]
fn the_rule_asks_for_the_grid_cell_in_the_worldspace_of_the_persistent_cell() {
    let mut asked = Vec::new();
    let found = location_cell_of_reference(
        "own",
        CellKind::Persistent {
            worldspace: Some(WORLDSPACE),
        },
        Some([-5000.0, 9000.0, 0.0]),
        |worldspace, grid| {
            asked.push((worldspace.to_owned(), grid));
            Some("grid cell")
        },
    );

    assert_eq!(found, Some("grid cell"));
    assert_eq!(asked, [(WORLDSPACE.to_owned(), (-2, 2))]);
}

#[test]
fn a_cell_outside_a_persistent_cell_never_asks_for_a_grid_cell() {
    let found =
        location_cell_of_reference("own", CellKind::Ordinary, Some([1.0, 2.0, 3.0]), |_, _| {
            panic!("an ordinary cell keeps its own location")
        });

    assert_eq!(found, Some("own"));
}

#[test]
fn two_worldspaces_with_the_same_grid_position_give_each_persistent_reference_its_own_cell() {
    let cells = || {
        vec![
            persistent("000C00:Test.esm", WORLDSPACE, None),
            cell(
                "000C01:Test.esm",
                WORLDSPACE,
                (1, 1),
                Some("000A01:Test.esm"),
            ),
            cell(
                "000C02:Test.esm",
                OTHER_WORLDSPACE,
                (1, 1),
                Some("000A02:Test.esm"),
            ),
        ]
    };
    let at = [5000.0, 5000.0, 0.0];

    assert_eq!(
        location_of(at, cells(), &QuestCatalog::default()),
        Some("000A01:Test.esm".to_owned())
    );
    let mut swapped = cells();
    swapped[0] = persistent("000C00:Test.esm", OTHER_WORLDSPACE, None);
    assert_eq!(
        location_of(at, swapped, &QuestCatalog::default()),
        Some("000A02:Test.esm".to_owned())
    );
}

#[test]
fn a_grid_cell_only_in_another_worldspace_gives_the_reference_no_location() {
    let cells = vec![
        persistent("000C00:Test.esm", WORLDSPACE, Some("000A00:Test.esm")),
        cell(
            "000C02:Test.esm",
            OTHER_WORLDSPACE,
            (1, 1),
            Some("000A02:Test.esm"),
        ),
    ];

    assert_eq!(
        location_of([5000.0, 5000.0, 0.0], cells, &QuestCatalog::default()),
        None
    );
}

#[test]
fn the_persistent_cell_is_never_the_grid_cell_even_at_its_placeholder_position() {
    let cells = vec![
        persistent("000C00:Test.esm", WORLDSPACE, Some("000A00:Test.esm")),
        cell(
            "000C01:Test.esm",
            WORLDSPACE,
            (0, 0),
            Some("000A01:Test.esm"),
        ),
    ];

    assert_eq!(
        location_of([100.0, 100.0, 0.0], cells, &QuestCatalog::default()),
        Some("000A01:Test.esm".to_owned())
    );
}

#[test]
fn the_persistent_cell_location_does_not_apply_where_the_grid_cell_has_none() {
    let cells = vec![
        persistent("000C00:Test.esm", WORLDSPACE, Some("000A00:Test.esm")),
        cell("000C01:Test.esm", WORLDSPACE, (-1, -1), None),
    ];

    assert_eq!(
        location_of([-1.0, -1.0, 0.0], cells, &QuestCatalog::default()),
        None
    );
}

#[test]
fn a_position_at_a_negative_multiple_of_4096_stands_in_the_cell_below_it() {
    let cells = vec![
        persistent("000C00:Test.esm", WORLDSPACE, None),
        cell(
            "000C01:Test.esm",
            WORLDSPACE,
            (-1, 0),
            Some("000A01:Test.esm"),
        ),
        cell(
            "000C02:Test.esm",
            WORLDSPACE,
            (-2, 0),
            Some("000A02:Test.esm"),
        ),
    ];

    assert_eq!(
        location_of([-4096.0, 0.0, 0.0], cells, &QuestCatalog::default()),
        Some("000A01:Test.esm".to_owned())
    );
}

#[test]
fn a_location_a_list_names_wins_over_the_grid_cell_of_a_persistent_reference() {
    let cells = vec![
        persistent("000C00:Test.esm", WORLDSPACE, None),
        cell(
            "000C01:Test.esm",
            WORLDSPACE,
            (0, 0),
            Some("000A01:Test.esm"),
        ),
    ];
    let catalog = QuestCatalog {
        location_entries: HashMap::from([(
            "000A09:Test.esm".to_owned(),
            vec![LocationRefEntry {
                list: LocationRefList::Persistent,
                ord: 0,
                is_actor: Some(false),
                reference: Some(REFERENCE.into()),
                ref_type: None,
                at_location: None,
                grid: None,
                actor_base: None,
            }],
        )]),
        ..QuestCatalog::default()
    };

    assert_eq!(
        location_of([100.0, 100.0, 0.0], cells, &catalog),
        Some("000A09:Test.esm".to_owned())
    );
}

#[test]
fn a_reference_without_a_position_in_a_persistent_cell_is_nowhere_not_at_the_origin_cell() {
    let rows = QuestWorldRows {
        references: vec![PlacedReferenceRow {
            position: None,
            ..reference_in("000C00:Test.esm", [0.0; 3])
        }],
        cells: vec![
            persistent("000C00:Test.esm", WORLDSPACE, Some("000A00:Test.esm")),
            cell(
                "000C01:Test.esm",
                WORLDSPACE,
                (0, 0),
                Some("000A01:Test.esm"),
            ),
        ],
        ..QuestWorldRows::default()
    };

    let world = WorldFacts::build(&rows, &QuestCatalog::default());

    assert_eq!(
        world.reference_location(REFERENCE),
        ReferenceLocation::Nowhere
    );
}

#[test]
fn a_reference_in_a_persistent_cell_without_a_worldspace_is_nowhere_not_at_the_cell_location() {
    let rows = QuestWorldRows {
        references: vec![reference_in("000C00:Test.esm", [10.0, 10.0, 0.0])],
        cells: vec![CellRow {
            worldspace: None,
            ..persistent("000C00:Test.esm", WORLDSPACE, Some("000A00:Test.esm"))
        }],
        ..QuestWorldRows::default()
    };

    let world = WorldFacts::build(&rows, &QuestCatalog::default());

    assert_eq!(
        world.reference_location(REFERENCE),
        ReferenceLocation::Nowhere
    );
}
