//! A model file with some node subtrees posed elsewhere than the file keeps them. The world
//! streamer keys meshes, colliders and caches by a path string, so a reposed model is named by
//! `<file>#<node>=<matrix>;...`: the file, then per node the matrix (16 f32 as hex bits, column
//! major) that carries the node's subtree in the file's model space.

use std::collections::HashMap;
use std::fmt::Write as _;

use glam::Mat4;

const VARIANT_SEPARATOR: char = '#';
const REPOSE_SEPARATOR: char = ';';
const NODE_MATRIX_SEPARATOR: char = '=';
const MATRIX_WORDS: usize = 16;
const HEX_DIGITS_PER_WORD: usize = 8;

#[derive(Debug, Clone, PartialEq)]
pub struct NodeRepose {
    pub node: String,
    /// Applied to the node's subtree in the file's model space.
    pub delta: Mat4,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ReposeError {
    #[error("repose {0:?} is not <node>=<matrix>")]
    Malformed(String),
    #[error("the matrix of repose {0:?} is not 16 hex words")]
    BadMatrix(String),
    #[error("the model has no node {0:?}")]
    NoSuchNode(String),
}

/// The part of a model path before a repose suffix.
pub fn file_of(path: &str) -> &str {
    path.split_once(VARIANT_SEPARATOR)
        .map_or(path, |(file, _)| file)
}

/// `file` itself when there is nothing to repose.
pub fn variant_path(file: &str, reposes: &[NodeRepose]) -> String {
    if reposes.is_empty() {
        return file.to_owned();
    }
    let reposes: Vec<String> = reposes
        .iter()
        .map(|repose| {
            format!(
                "{}{NODE_MATRIX_SEPARATOR}{}",
                escape(&repose.node),
                matrix_hex(&repose.delta)
            )
        })
        .collect();
    format!(
        "{file}{VARIANT_SEPARATOR}{}",
        reposes.join(&REPOSE_SEPARATOR.to_string())
    )
}

pub fn parse_variant_path(path: &str) -> Result<(&str, Vec<NodeRepose>), ReposeError> {
    let Some((file, suffix)) = path.split_once(VARIANT_SEPARATOR) else {
        return Ok((path, Vec::new()));
    };
    let reposes = suffix
        .split(REPOSE_SEPARATOR)
        .map(|part| {
            let (node, hex) = part
                .split_once(NODE_MATRIX_SEPARATOR)
                .ok_or_else(|| ReposeError::Malformed(part.to_owned()))?;
            Ok(NodeRepose {
                node: unescape(node),
                delta: matrix_from_hex(hex)
                    .ok_or_else(|| ReposeError::BadMatrix(part.to_owned()))?,
            })
        })
        .collect::<Result<_, ReposeError>>()?;
    Ok((file, reposes))
}

/// The delta of the nearest of each node and its ancestors that is named in `reposes`, by node
/// index; a node outside every named subtree is `None`.
pub fn adjustments_by_node(
    document: &gltf::Document,
    reposes: &[NodeRepose],
) -> Result<Vec<Option<Mat4>>, ReposeError> {
    if let Some(missing) = reposes.iter().find(|repose| {
        !document
            .nodes()
            .any(|node| node.name() == Some(&repose.node))
    }) {
        return Err(ReposeError::NoSuchNode(missing.node.clone()));
    }
    let mut parent = vec![None; document.nodes().len()];
    for node in document.nodes() {
        for child in node.children() {
            parent[child.index()] = Some(node.index());
        }
    }
    let own: Vec<Option<Mat4>> = document
        .nodes()
        .map(|node| {
            let name = node.name()?;
            reposes
                .iter()
                .find(|repose| repose.node == name)
                .map(|repose| repose.delta)
        })
        .collect();
    Ok((0..own.len())
        .map(|start| {
            std::iter::successors(Some(start), |&index| parent[index]).find_map(|index| own[index])
        })
        .collect())
}

/// The same as [`adjustments_by_node`], by node name (the first node of a name wins).
pub fn adjustments_by_name(
    document: &gltf::Document,
    reposes: &[NodeRepose],
) -> Result<HashMap<String, Mat4>, ReposeError> {
    let mut by_name = HashMap::new();
    for (node, adjustment) in document
        .nodes()
        .zip(adjustments_by_node(document, reposes)?)
    {
        if let (Some(name), Some(adjustment)) = (node.name(), adjustment) {
            by_name.entry(name.to_owned()).or_insert(adjustment);
        }
    }
    Ok(by_name)
}

fn escape(node: &str) -> String {
    node.replace('%', "%25")
        .replace(VARIANT_SEPARATOR, "%23")
        .replace(REPOSE_SEPARATOR, "%3B")
        .replace(NODE_MATRIX_SEPARATOR, "%3D")
}

fn unescape(node: &str) -> String {
    node.replace("%3D", &NODE_MATRIX_SEPARATOR.to_string())
        .replace("%3B", &REPOSE_SEPARATOR.to_string())
        .replace("%23", &VARIANT_SEPARATOR.to_string())
        .replace("%25", "%")
}

fn matrix_hex(matrix: &Mat4) -> String {
    matrix
        .to_cols_array()
        .iter()
        .fold(String::new(), |mut hex, value| {
            let _ = write!(hex, "{:08x}", value.to_bits());
            hex
        })
}

fn matrix_from_hex(hex: &str) -> Option<Mat4> {
    if hex.len() != MATRIX_WORDS * HEX_DIGITS_PER_WORD || !hex.is_ascii() {
        return None;
    }
    let mut words = [0.0_f32; MATRIX_WORDS];
    for (word, digits) in words
        .iter_mut()
        .zip(hex.as_bytes().chunks(HEX_DIGITS_PER_WORD))
    {
        let digits = std::str::from_utf8(digits).ok()?;
        *word = f32::from_bits(u32::from_str_radix(digits, 16).ok()?);
    }
    Some(Mat4::from_cols_array(&words))
}

#[cfg(test)]
mod tests {
    use glam::{Quat, Vec3};

    use super::*;

    fn repose(node: &str, delta: Mat4) -> NodeRepose {
        NodeRepose {
            node: node.to_owned(),
            delta,
        }
    }

    fn document(nodes: &str) -> gltf::Document {
        let json = format!(r#"{{"asset":{{"version":"2.0"}},"nodes":[{nodes}]}}"#);
        gltf::Gltf::from_slice(json.as_bytes()).unwrap().document
    }

    #[test]
    fn a_path_without_reposes_is_the_file() {
        assert_eq!(variant_path("a/b.glb", &[]), "a/b.glb");
        assert_eq!(parse_variant_path("a/b.glb").unwrap(), ("a/b.glb", vec![]));
        assert_eq!(file_of("a/b.glb"), "a/b.glb");
    }

    #[test]
    fn reposes_survive_the_path_bit_for_bit_with_odd_node_names() {
        let delta = Mat4::from_rotation_translation(
            Quat::from_rotation_y(0.3),
            Vec3::new(0.1, -2.0, f32::MIN_POSITIVE),
        );
        let reposes = [
            repose("CFront=Sight;#%", delta),
            repose("CBarrel", Mat4::IDENTITY),
        ];
        let path = variant_path("a/b.glb", &reposes);
        let (file, parsed) = parse_variant_path(&path).unwrap();
        assert_eq!(file, "a/b.glb");
        assert_eq!(file_of(&path), "a/b.glb");
        assert_eq!(parsed, reposes);
    }

    #[test]
    fn different_matrices_make_different_paths() {
        let moved =
            |x: f32| variant_path("a.glb", &[repose("C", Mat4::from_translation(Vec3::X * x))]);
        assert_ne!(moved(1.0), moved(1.0 + f32::EPSILON));
    }

    #[test]
    fn a_malformed_suffix_is_an_error() {
        assert_eq!(
            parse_variant_path("a.glb#nomatrix"),
            Err(ReposeError::Malformed("nomatrix".to_owned()))
        );
        assert_eq!(
            parse_variant_path("a.glb#C=zz"),
            Err(ReposeError::BadMatrix("C=zz".to_owned()))
        );
    }

    #[test]
    fn the_nearest_named_ancestor_decides_a_nodes_adjustment() {
        let document = document(
            r#"{"name":"Root","children":[1,4]},
               {"name":"COuter","children":[2]},
               {"name":"CInner","children":[3]},
               {"name":"Leaf"},
               {"name":"Other"}"#,
        );
        let outer = Mat4::from_translation(Vec3::X);
        let inner = Mat4::from_translation(Vec3::Y);

        let adjustments = adjustments_by_node(
            &document,
            &[repose("COuter", outer), repose("CInner", inner)],
        )
        .unwrap();

        assert_eq!(
            adjustments,
            [None, Some(outer), Some(inner), Some(inner), None]
        );
    }

    #[test]
    fn a_repose_of_a_node_the_model_lacks_is_an_error() {
        let document = document(r#"{"name":"Root"}"#);
        assert_eq!(
            adjustments_by_node(&document, &[repose("CGone", Mat4::IDENTITY)]),
            Err(ReposeError::NoSuchNode("CGone".to_owned()))
        );
    }
}
