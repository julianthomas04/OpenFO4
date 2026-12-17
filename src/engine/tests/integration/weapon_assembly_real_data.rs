//! Every placed weapon base of a converted installation, assembled from its default mods and the
//! converted GLBs: each mod with a model must find its connect point, the placed parts must form
//! one contiguous object, and the poses of the reference weapons must match the pinned values.
//!
//! Ignored by default (needs an installation converted by an installer that writes the weapon
//! columns and connect point extras). Run with
//! `OPENFO4_INSTALL_DIR=<install> cargo test --test integration weapon_assembly_real_data -- --ignored --nocapture`;
//! `OPENFO4_DB` optionally overrides the database.

use crate::common;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use glam::{Mat4, Quat, Vec3};
use openfo4::assets::db::DbClient;
use openfo4::assets::db::collision_layers::PlayerCollisionLayers;
use openfo4::assets::db::weapons::WeaponRow;
use openfo4::assets::types::glb_key::glb_key;
use openfo4::assets::types::mesh::CpuMesh;
use openfo4::assets::types::model_repose::adjustments_by_name;
use openfo4::assets::types::weapon_assembly::{Assembly, ConnectInfo, ModRow, assemble};
use openfo4::assets::types::weapon_model::read_connect_info;
use openfo4::sim::collision::{ColShape, load_sidecar_file};
use openfo4::sim::collision_repose::repose_shapes;
use rusqlite::{Connection, OpenFlags};

/// Parts closer than this (engine units) count as touching.
const TOUCH_TOLERANCE: f32 = 0.01;
/// The vanilla missile launcher barrel leaves a 0.055 gap to its receiver.
const MISSILE_LAUNCHER: &str = "03F6F8:Fallout4.esm";
const MISSILE_LAUNCHER_TOUCH_TOLERANCE: f32 = 0.06;
const POSE_TOLERANCE: f32 = 1e-4;

fn touch_tolerance(form_key: &str) -> f32 {
    if form_key == MISSILE_LAUNCHER {
        MISSILE_LAUNCHER_TOUCH_TOLERANCE
    } else {
        TOUCH_TOLERANCE
    }
}

fn placed_weapon_bases(path: &Path) -> Vec<String> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let mut stmt = conn
        .prepare(
            "SELECT DISTINCT base_object FROM placed_objects
             WHERE base_object IN (SELECT form_key FROM weapons)",
        )
        .unwrap();
    stmt.query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn glb_path(root: &Path, model_path: &str) -> String {
    format!("{}/{}", root.to_str().unwrap(), glb_key(model_path))
}

fn connect_info(root: &Path, model_path: &str) -> Option<Arc<ConnectInfo>> {
    read_connect_info(root, model_path).ok().map(Arc::new)
}

type Bounds = (Vec3, Vec3);

fn part_bounds(root: &Path, model_path: &str, part_to_weapon: Mat4) -> Option<Bounds> {
    let meshes = CpuMesh::load(&glb_path(root, model_path)).ok()?;
    let mut bounds: Option<Bounds> = None;
    for vertex in meshes.iter().flat_map(|mesh| &mesh.vertices) {
        let point = part_to_weapon.transform_point3(Vec3::from(vertex.position));
        bounds = Some(bounds.map_or((point, point), |(min, max)| {
            (min.min(point), max.max(point))
        }));
    }
    bounds
}

fn gap(a: Bounds, b: Bounds) -> f32 {
    let separation = (a.0 - b.1).max(b.0 - a.1).max(Vec3::ZERO);
    separation.length()
}

/// Every bounded part can be reached from the first through parts that touch.
fn is_contiguous(bounds: &[Bounds], touch_tolerance: f32) -> bool {
    let Some(&first) = bounds.first() else {
        return true;
    };
    let mut reached = vec![first];
    let mut pending: Vec<Bounds> = bounds[1..].to_vec();
    loop {
        let before = pending.len();
        let mut apart = Vec::new();
        for candidate in pending {
            if reached
                .iter()
                .any(|known| gap(*known, candidate) <= touch_tolerance)
            {
                reached.push(candidate);
            } else {
                apart.push(candidate);
            }
        }
        pending = apart;
        if pending.is_empty() || pending.len() == before {
            return pending.is_empty();
        }
    }
}

struct Outcome {
    assembly: Assembly,
    expected_mod_parts: usize,
    contiguous: bool,
}

fn assemble_weapon(
    root: &Path,
    weapon: &WeaponRow,
    mods: &HashMap<String, ModRow>,
) -> Option<Outcome> {
    let base_model = weapon.model_path.as_deref()?;
    let default_mods = weapon.default_mods.as_deref().unwrap_or_default();
    let base_connect = connect_info(root, base_model)?;
    let assembly = assemble(
        base_model,
        base_connect,
        default_mods,
        |key| mods.get(key).cloned(),
        |model| connect_info(root, model),
    );
    let expected_mod_parts = default_mods
        .iter()
        .filter(|key| mods.get(*key).is_some_and(|row| row.model_path.is_some()))
        .count();
    let bounds: Vec<Bounds> = assembly
        .parts()
        .filter(|part| part.connect.has_geometry)
        .filter_map(|part| part_bounds(root, &part.model_path, part.part_to_weapon))
        .collect();
    Some(Outcome {
        contiguous: is_contiguous(&bounds, touch_tolerance(&weapon.form_key)),
        assembly,
        expected_mod_parts,
    })
}

struct Installation {
    root: PathBuf,
    placed: Vec<String>,
    weapons: Vec<WeaponRow>,
    mods: HashMap<String, ModRow>,
}

fn load_installation() -> Installation {
    let root = common::asset_root();
    let database = common::database_path();
    let placed = placed_weapon_bases(&database);
    assert!(
        !placed.is_empty(),
        "no placed weapon bases in {}",
        database.display()
    );
    let db = DbClient::new(database.to_str().unwrap()).unwrap();
    let weapons = db
        .get_weapons()
        .unwrap()
        .expect("database predates weapon assembly: reinstall");
    let keys: Vec<String> = weapons
        .iter()
        .flat_map(|weapon| weapon.default_mods.iter().flatten().cloned())
        .collect();
    let mods = db
        .get_mod_models(&keys)
        .unwrap()
        .expect("database predates weapon assembly: reinstall")
        .into_iter()
        .map(|row| (row.form_key, row.row))
        .collect();
    Installation {
        root,
        placed,
        weapons,
        mods,
    }
}

#[test]
#[ignore = "needs a converted installation with weapon assembly data"]
fn every_placed_weapon_assembles_into_one_contiguous_object() {
    let Installation {
        root,
        placed,
        weapons,
        mods,
    } = load_installation();

    let mut failures = Vec::new();
    let mut parts_placed = 0;
    let mut parts_expected = 0;
    let placed_with_model = weapons
        .iter()
        .filter(|weapon| placed.contains(&weapon.form_key) && weapon.model_path.is_some());
    for weapon in placed_with_model {
        let label = format!(
            "{} ({})",
            weapon.form_key,
            weapon.editor_id.as_deref().unwrap_or("?")
        );
        let Some(outcome) = assemble_weapon(&root, weapon, &mods) else {
            failures.push(format!("{label}: base model missing or unreadable"));
            continue;
        };
        let mod_parts = outcome.assembly.mods.len();
        parts_placed += mod_parts;
        parts_expected += outcome.expected_mod_parts;
        if mod_parts != outcome.expected_mod_parts
            || !outcome.assembly.unmatched.is_empty()
            || !outcome.assembly.unresolved.is_empty()
        {
            failures.push(format!(
                "{label}: placed {mod_parts}/{} parts, unmatched {:?}, unresolved {:?}",
                outcome.expected_mod_parts, outcome.assembly.unmatched, outcome.assembly.unresolved
            ));
        }
        if !outcome.contiguous {
            failures.push(format!("{label}: parts are not contiguous"));
        }
    }
    println!(
        "{} placed weapon bases, {parts_placed}/{parts_expected} mod parts placed",
        placed.len()
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

const NO_ROTATION: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

struct ExpectedPart {
    attach_point: &'static str,
    translation: [f32; 3],
    rotation: [f32; 4],
}

struct ExpectedWeapon {
    form_key: &'static str,
    parts: Vec<ExpectedPart>,
}

const fn part(
    attach_point: &'static str,
    translation: [f32; 3],
    rotation: [f32; 4],
) -> ExpectedPart {
    ExpectedPart {
        attach_point,
        translation,
        rotation,
    }
}

/// Part poses of four reference weapons, one per kind of attachment: a gun with a rotated
/// receiver chain, a gun whose parts sit on child nodes, a melee grip whose point and root
/// rotations cancel, and a barrel with a half-turn root.
#[allow(
    clippy::unreadable_literal,
    clippy::excessive_precision,
    reason = "reference numbers are copied verbatim from the converter output"
)]
fn reference_weapons() -> Vec<ExpectedWeapon> {
    vec![
        ExpectedWeapon {
            form_key: "004822:Fallout4.esm",
            parts: vec![
                part(
                    "ap_gun_receiver",
                    [0.0; 3],
                    [0.0016746, 0.0010086, -0.0037573, 0.9999910],
                ),
                part(
                    "ap_gun_Grip",
                    [-0.003941, -0.237597, 0.059347],
                    [0.0033503, 0.0020183, -0.0075145, 0.9999641],
                ),
                part(
                    "ap_gun_Barrel",
                    [-0.003486, 0.493085, -1.849804],
                    [0.0016750, 0.0010090, -0.0037573, 0.9999910],
                ),
                part(
                    "ap_gun_Mag",
                    [-0.003489, -0.184850, 0.037262],
                    [0.0016749, 0.0010090, -0.0037573, 0.9999910],
                ),
            ],
        },
        ExpectedWeapon {
            form_key: "024F55:Fallout4.esm",
            parts: vec![
                part("ap_gun_receiver", [0.0; 3], NO_ROTATION),
                part(
                    "ap_gun_Barrel",
                    [0.001051, 0.101627, -2.638135],
                    NO_ROTATION,
                ),
                part("ap_gun_Grip", [0.0; 3], NO_ROTATION),
                part("ap_gun_Mag", [-0.249569, -0.065448, -0.962629], NO_ROTATION),
                part("ap_gun_Scope", [0.000465, 0.259985, -0.247886], NO_ROTATION),
            ],
        },
        ExpectedWeapon {
            form_key: "08E736:Fallout4.esm",
            parts: vec![part("ap_melee_Material", [0.0; 3], NO_ROTATION)],
        },
        ExpectedWeapon {
            form_key: MISSILE_LAUNCHER,
            parts: vec![part(
                "ap_gun_Barrel",
                [0.0, 1.098690, 1.027684],
                [0.0, -1.0, 0.0, 0.0],
            )],
        },
    ]
}

fn pose(translation: [f32; 3], rotation: [f32; 4]) -> Mat4 {
    Mat4::from_rotation_translation(
        Quat::from_xyzw(rotation[0], rotation[1], rotation[2], rotation[3]),
        Vec3::from(translation),
    )
}

fn assert_matrix_close(label: &str, actual: Mat4, expected: Mat4) {
    let worst = actual
        .to_cols_array()
        .iter()
        .zip(expected.to_cols_array())
        .map(|(a, e)| (a - e).abs())
        .fold(0.0, f32::max);
    assert!(
        worst <= POSE_TOLERANCE,
        "{label}: {actual:?} != {expected:?} (off by {worst})"
    );
}

#[test]
#[ignore = "needs a converted installation with weapon assembly data"]
fn the_reference_weapons_assemble_to_the_pinned_part_poses() {
    let installation = load_installation();
    let mut checked = 0;
    for expected in reference_weapons() {
        let weapon = installation
            .weapons
            .iter()
            .find(|weapon| weapon.form_key == expected.form_key)
            .unwrap_or_else(|| panic!("{} is not in the database", expected.form_key));
        let outcome = assemble_weapon(&installation.root, weapon, &installation.mods)
            .unwrap_or_else(|| panic!("{} did not assemble", expected.form_key));
        assert_eq!(
            outcome.assembly.mods.len(),
            expected.parts.len(),
            "{}: placed parts",
            expected.form_key
        );
        for expected_part in &expected.parts {
            let placed = outcome
                .assembly
                .mods
                .iter()
                .find(|placed| {
                    placed
                        .mod_key
                        .as_ref()
                        .and_then(|key| installation.mods.get(key))
                        .and_then(|row| row.attach_point_name.as_deref())
                        == Some(expected_part.attach_point)
                })
                .unwrap_or_else(|| {
                    panic!(
                        "{}: no part at {}",
                        expected.form_key, expected_part.attach_point
                    )
                });
            assert_matrix_close(
                &format!("{} {}", expected.form_key, expected_part.attach_point),
                placed.part_to_weapon,
                pose(expected_part.translation, expected_part.rotation),
            );
            checked += 1;
        }
    }
    println!("{checked} part poses match the pinned values");
}

const WORLD_REPOSE_TOLERANCE: f32 = 1e-4;

/// Name, form key, and how many shapes are owned below a moved node.
const WEAPONS_WITH_MOVED_NODES: [(&str, &str, usize); 4] = [
    ("hunting rifle", "04F46A:Fallout4.esm", 1),
    ("laser gun", "09983B:Fallout4.esm", 0),
    ("combat shotgun", "14831C:Fallout4.esm", 1),
    ("missile launcher", MISSILE_LAUNCHER, 0),
];

/// The world draws each placed part as its file with the subtrees of the moved nodes reposed. The
/// node origins land where the first-person assembly puts them, only the vertices below a moved
/// node move, and only the shapes owned by a node below a moved node follow.
#[test]
#[ignore = "needs a converted installation with weapon assembly data"]
fn the_world_poses_moved_nodes_where_first_person_puts_them_and_moves_only_their_shapes() {
    let Installation {
        root,
        weapons,
        mods,
        ..
    } = load_installation();

    for (name, form_key, expected_moved_shapes) in WEAPONS_WITH_MOVED_NODES {
        let weapon = weapons
            .iter()
            .find(|weapon| weapon.form_key == form_key)
            .unwrap_or_else(|| panic!("{name} is not in the database"));
        let assembly = assemble_weapon(&root, weapon, &mods).unwrap().assembly;
        let mut moved_shapes = 0;
        let mut moved_vertices = 0;
        for part in assembly
            .mods
            .iter()
            .filter(|part| !part.moved_nodes.is_empty())
        {
            let file = glb_key(&part.model_path);
            let full_path = glb_path(&root, &part.model_path);
            let reposes = part.reposes();

            for node in &part.moved_nodes {
                let node_world = part
                    .connect
                    .child_nodes
                    .iter()
                    .find(|child| child.name == node.name)
                    .unwrap()
                    .node_world;
                let world_origin = (part.part_to_weapon * node.model_delta * node_world)
                    .transform_point3(Vec3::ZERO);
                let first_person_origin = node.node_to_weapon.transform_point3(Vec3::ZERO);
                println!(
                    "{name}: {} {} world {world_origin} first person {first_person_origin}",
                    part.model_path, node.name
                );
                assert!(
                    world_origin.distance(first_person_origin) < WORLD_REPOSE_TOLERANCE,
                    "{name} {}",
                    node.name
                );
            }

            let plain = CpuMesh::load(&full_path).unwrap();
            let reposed = CpuMesh::load_model_reposed(&full_path, &reposes)
                .unwrap()
                .meshes;
            assert_eq!(plain.len(), reposed.len(), "{name}: {file}");
            for (before, after) in plain.iter().zip(&reposed) {
                assert_eq!(before.vertices.len(), after.vertices.len());
                for vertex in &after.vertices {
                    let attributes = vertex
                        .position
                        .iter()
                        .chain(&vertex.normal)
                        .chain(&vertex.tangent)
                        .chain(&vertex.tex_coords);
                    assert!(
                        attributes.into_iter().all(|value| value.is_finite()),
                        "{name}: {file} has a non-finite vertex attribute"
                    );
                }
                for (a, b) in before.vertices.iter().zip(&after.vertices) {
                    let (from, to) = (Vec3::from(a.position), Vec3::from(b.position));
                    if from == to {
                        continue;
                    }
                    assert!(
                        reposes.iter().any(|repose| {
                            repose.delta.transform_point3(from).distance(to)
                                < WORLD_REPOSE_TOLERANCE
                        }),
                        "{name}: {file} vertex moved without a delta"
                    );
                    moved_vertices += usize::from(from.distance(to) > WORLD_REPOSE_TOLERANCE);
                }
            }

            let sidecar = format!("{}.col.json", file.strip_suffix(".glb").unwrap());
            let Some(sidecar) = load_sidecar_file(
                &format!("{}/{sidecar}", root.to_str().unwrap()),
                &PlayerCollisionLayers::all_solid(),
            ) else {
                continue;
            };
            let document = gltf::Gltf::open(&full_path).unwrap().document;
            let deltas = adjustments_by_name(&document, &reposes).unwrap();
            let after = repose_shapes(&sidecar.shapes, &deltas);
            for (before, after) in sidecar.shapes.iter().zip(&after) {
                let follows = before
                    .node
                    .as_ref()
                    .is_some_and(|node| deltas.contains_key(node));
                assert_eq!(
                    follows,
                    format!("{:?}", before.shape) != format!("{:?}", after.shape),
                    "{name}: shape of node {:?}",
                    before.node
                );
                moved_shapes += usize::from(follows);
            }
        }
        println!("{name}: moved vertices {moved_vertices}, moved shapes {moved_shapes}");
        assert!(moved_vertices > 0, "{name}: no geometry moved");
        assert_eq!(moved_shapes, expected_moved_shapes, "{name}");
    }
}

type Aabb = (Vec3, Vec3);

fn grow(aabb: Option<Aabb>, point: Vec3) -> Aabb {
    aabb.map_or((point, point), |(min, max)| {
        (min.min(point), max.max(point))
    })
}

/// The box around a convex shape's points, posed as the bake poses it.
fn convex_bounds(shape: &ColShape) -> Aabb {
    let ColShape::Convex {
        center,
        rotation,
        vertices,
        ..
    } = shape
    else {
        panic!("{shape:?} is not convex");
    };
    vertices
        .iter()
        .fold(None, |aabb, vertex| {
            Some(grow(aabb, *center + *rotation * *vertex))
        })
        .unwrap()
}

/// Where the sight meshes and the sight shapes of the world files stand in the part's model space
/// once reposed: a shape belongs where the mesh of its node is.
#[test]
#[ignore = "needs a converted installation with weapon assembly data"]
fn the_reposed_shapes_of_a_node_coincide_with_the_reposed_mesh_of_that_node() {
    let Installation {
        root,
        weapons,
        mods,
        ..
    } = load_installation();

    for (name, form_key) in [
        ("hunting rifle", "04F46A:Fallout4.esm"),
        ("combat shotgun", "14831C:Fallout4.esm"),
    ] {
        let weapon = weapons.iter().find(|w| w.form_key == form_key).unwrap();
        let assembly = assemble_weapon(&root, weapon, &mods).unwrap().assembly;
        for part in assembly
            .mods
            .iter()
            .filter(|part| !part.moved_nodes.is_empty())
        {
            let file = glb_key(&part.model_path);
            let full_path = glb_path(&root, &part.model_path);
            let reposes = part.reposes();
            let plain = CpuMesh::load(&full_path).unwrap();
            let reposed = CpuMesh::load_model_reposed(&full_path, &reposes)
                .unwrap()
                .meshes;
            let moved_mesh = plain
                .iter()
                .zip(&reposed)
                .flat_map(|(a, b)| a.vertices.iter().zip(&b.vertices))
                .filter(|(a, b)| Vec3::from(a.position) != Vec3::from(b.position))
                .fold(None, |aabb, (_, b)| {
                    Some(grow(aabb, Vec3::from(b.position)))
                });
            let sidecar = format!("{}.col.json", file.strip_suffix(".glb").unwrap());
            let Some(sidecar) = load_sidecar_file(
                &format!("{}/{sidecar}", root.to_str().unwrap()),
                &PlayerCollisionLayers::all_solid(),
            ) else {
                continue;
            };
            let document = gltf::Gltf::open(&full_path).unwrap().document;
            let deltas = adjustments_by_name(&document, &reposes).unwrap();
            let after = repose_shapes(&sidecar.shapes, &deltas);
            for (before, after) in sidecar.shapes.iter().zip(&after) {
                if !before
                    .node
                    .as_ref()
                    .is_some_and(|node| deltas.contains_key(node))
                {
                    continue;
                }
                let (before_box, after_box) =
                    (convex_bounds(&before.shape), convex_bounds(&after.shape));
                println!(
                    "{name}: {file} node {:?}\n  shape before {before_box:?}\n  shape after  {after_box:?}\n  mesh after   {moved_mesh:?}\n  {:?} / {:?}",
                    before.node, before.shape, after.shape
                );
                let (mesh_min, mesh_max) = moved_mesh.unwrap();
                assert!(
                    (after_box.0 - mesh_min).abs().max_element() < SHAPE_MESH_TOLERANCE
                        && (after_box.1 - mesh_max).abs().max_element() < SHAPE_MESH_TOLERANCE,
                    "{name}: {file} shape {after_box:?} is not where the mesh {moved_mesh:?} is"
                );
            }
        }
    }
}

const SHAPE_MESH_TOLERANCE: f32 = 0.1;
