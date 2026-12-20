//! The collision-marker boxes of the Commonwealth's persistent cell `018AA2`, whose references
//! the streamer hands to the grid cells they stand in. Most of them sit on layers that never touch
//! the player (nav cutters, actor zones); those must not be built. Ignored by default (needs an
//! installation converted with the `collision_layer` column).

use std::collections::{BTreeSet, HashMap, HashSet};

use super::real_install::{commonwealth_collision, installed_db};
use super::ref_model::spawns;
use crate::assets::db::collision_layers::LayerSolidity;
use crate::assets::db::placed_primitives::{COLLISION_MARKER_BASE, PrimitiveLayer, PrimitiveShape};

const WORLDSPACE_PERSISTENT_CELL: &str = "018AA2:Fallout4.esm";
const MARKER_BOXES: usize = 54;
const NEVER_TOUCHING_BOXES: usize = 51;
const CELL_SIZE: f64 = 4096.0;

#[test]
#[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR)"]
fn the_marker_boxes_of_the_persistent_cell_on_layers_that_never_touch_the_player_are_not_built() {
    let db = installed_db();
    let markers: Vec<_> = db
        .get_placed_objects(WORLDSPACE_PERSISTENT_CELL)
        .expect("the persistent cell's references read")
        .into_iter()
        .filter(|object| object.base_object.as_deref() == Some(COLLISION_MARKER_BASE))
        .collect();
    let keys: Vec<&str> = markers
        .iter()
        .filter_map(|object| object.form_key.as_deref())
        .collect();
    let primitives = db
        .get_placed_primitives(&keys)
        .expect("the marker primitives read");
    let layers = db
        .get_player_collision_layers()
        .expect("the player collision layers resolve");
    let boxes: Vec<_> = markers
        .iter()
        .filter(|object| {
            object
                .form_key
                .as_deref()
                .and_then(|key| primitives.get(key))
                .is_some_and(|primitive| primitive.shape == PrimitiveShape::Box)
        })
        .collect();
    let touching: Vec<_> = boxes
        .iter()
        .filter(|object| {
            let key = object.form_key.as_deref().unwrap();
            layers.solidity(match primitives[key].collision_layer {
                PrimitiveLayer::On(layer) => Some(layer),
                PrimitiveLayer::Unset | PrimitiveLayer::Unreadable => None,
            }) != LayerSolidity::NeverTouchesPlayer
        })
        .collect();
    let expected_built: HashSet<&str> = touching
        .iter()
        .filter(|object| spawns(object, &HashMap::new()))
        .filter_map(|object| object.form_key.as_deref())
        .collect();
    let box_keys: HashSet<&str> = boxes
        .iter()
        .filter_map(|object| object.form_key.as_deref())
        .collect();
    let grids: BTreeSet<(i32, i32)> = boxes
        .iter()
        .map(|object| {
            (
                (object.position_x / CELL_SIZE).floor() as i32,
                (object.position_y / CELL_SIZE).floor() as i32,
            )
        })
        .collect();
    let grids: Vec<_> = grids.into_iter().collect();

    let built: HashSet<String> = commonwealth_collision(&grids)
        .into_iter()
        .flatten()
        .flat_map(|(batch, _)| batch.primitives.clone())
        .map(|primitive| primitive.ref_key)
        .filter(|key| box_keys.contains(key.as_str()))
        .collect();

    println!(
        "{WORLDSPACE_PERSISTENT_CELL}: {} marker boxes in {} grid cells, {} on a layer that touches the player or has none, {} of those spawn, {} built",
        boxes.len(),
        grids.len(),
        touching.len(),
        expected_built.len(),
        built.len()
    );
    assert_eq!(boxes.len(), MARKER_BOXES);
    assert_eq!(boxes.len() - touching.len(), NEVER_TOUCHING_BOXES);
    assert_eq!(
        built.iter().map(String::as_str).collect::<HashSet<_>>(),
        expected_built
    );
}
