//! Synthetic GLB files for the skinning tests: a bare node hierarchy, and a hierarchy plus one
//! skinned triangle whose vertices each use another skin joint.

use crate::anim::test_glb::glb_container;

pub(crate) fn skeleton_glb(nodes: &str) -> Vec<u8> {
    let json = format!(r#"{{"asset":{{"version":"2.0"}},"nodes":[{nodes}]}}"#);
    glb_container(&json, &[])
}

/// `nodes` are the JSON objects of the hierarchy; `skin_joints` the node indices the skin lists.
/// A node named `BodyMesh` carrying the triangle is appended after them.
pub(crate) fn skinned_glb(nodes: &str, skin_joints: &[usize]) -> Vec<u8> {
    skinned_glb_with_binds(
        nodes,
        skin_joints,
        &vec![glam::Mat4::IDENTITY; skin_joints.len()],
    )
}

pub(crate) fn skinned_glb_with_binds(
    nodes: &str,
    skin_joints: &[usize],
    binds: &[glam::Mat4],
) -> Vec<u8> {
    assert_eq!(skin_joints.len(), binds.len());
    let mut bin = Vec::new();
    let mut view = |bytes: &[u8]| {
        let offset = bin.len();
        bin.extend(bytes);
        bin.resize(bin.len().next_multiple_of(4), 0);
        (offset, bytes.len())
    };
    let positions: Vec<u8> = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect();
    let joints: Vec<u8> = (0..3)
        .flat_map(|vertex| [(vertex % skin_joints.len()) as u8, 0, 0, 0])
        .collect();
    let weights: Vec<u8> = (0..3)
        .flat_map(|_| [1.0_f32, 0.0, 0.0, 0.0])
        .flat_map(f32::to_le_bytes)
        .collect();
    let indices: Vec<u8> = [0_u16, 1, 2]
        .into_iter()
        .flat_map(u16::to_le_bytes)
        .collect();
    let inverse_binds: Vec<u8> = binds
        .iter()
        .flat_map(glam::Mat4::to_cols_array)
        .flat_map(f32::to_le_bytes)
        .collect();
    let views = [positions, joints, weights, indices, inverse_binds].map(|bytes| view(&bytes));
    let buffer_views = views
        .iter()
        .map(|(offset, length)| {
            format!(r#"{{"buffer":0,"byteOffset":{offset},"byteLength":{length}}}"#)
        })
        .collect::<Vec<_>>()
        .join(",");
    let joint_list = skin_joints
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let json = format!(
        r#"{{"asset":{{"version":"2.0"}},
        "buffers":[{{"byteLength":{length}}}],
        "bufferViews":[{buffer_views}],
        "accessors":[
            {{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]}},
            {{"bufferView":1,"componentType":5121,"count":3,"type":"VEC4"}},
            {{"bufferView":2,"componentType":5126,"count":3,"type":"VEC4"}},
            {{"bufferView":3,"componentType":5123,"count":3,"type":"SCALAR"}},
            {{"bufferView":4,"componentType":5126,"count":{joint_count},"type":"MAT4"}}],
        "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0,"JOINTS_0":1,"WEIGHTS_0":2}},"indices":3}}]}}],
        "skins":[{{"joints":[{joint_list}],"inverseBindMatrices":4}}],
        "nodes":[{nodes},{{"name":"BodyMesh","mesh":0,"skin":0}}]}}"#,
        length = bin.len(),
        joint_count = skin_joints.len(),
    );
    glb_container(&json, &bin)
}

/// Two triangles with distinct skins, inverse binds, and joint orders.
pub(crate) fn two_skin_glb() -> Vec<u8> {
    let positions: Vec<u8> = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect();
    let joints: Vec<u8> = [0_u8, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0].into();
    let weights: Vec<u8> = (0..3)
        .flat_map(|_| [1.0_f32, 0.0, 0.0, 0.0])
        .flat_map(f32::to_le_bytes)
        .collect();
    let indices: Vec<u8> = [0_u16, 1, 2]
        .into_iter()
        .flat_map(u16::to_le_bytes)
        .collect();
    let binds = [
        glam::Mat4::from_translation(glam::Vec3::X),
        glam::Mat4::from_translation(glam::Vec3::Y),
        glam::Mat4::from_translation(glam::Vec3::Z * 2.0),
        glam::Mat4::from_translation(glam::Vec3::X * 3.0),
    ];
    let bind_bytes: Vec<u8> = binds
        .iter()
        .flat_map(glam::Mat4::to_cols_array)
        .flat_map(f32::to_le_bytes)
        .collect();
    let mut bin = Vec::new();
    let mut views = Vec::new();
    for bytes in [
        &positions[..],
        &joints,
        &weights,
        &indices,
        &bind_bytes[..128],
        &bind_bytes[128..],
    ] {
        views.push(format!(
            r#"{{"buffer":0,"byteOffset":{},"byteLength":{}}}"#,
            bin.len(),
            bytes.len()
        ));
        bin.extend_from_slice(bytes);
        bin.resize(bin.len().next_multiple_of(4), 0);
    }
    let json = format!(
        r#"{{"asset":{{"version":"2.0"}},
        "buffers":[{{"byteLength":{}}}],"bufferViews":[{}],
        "accessors":[
            {{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]}},
            {{"bufferView":1,"componentType":5121,"count":3,"type":"VEC4"}},
            {{"bufferView":2,"componentType":5126,"count":3,"type":"VEC4"}},
            {{"bufferView":3,"componentType":5123,"count":3,"type":"SCALAR"}},
            {{"bufferView":4,"componentType":5126,"count":2,"type":"MAT4"}},
            {{"bufferView":5,"componentType":5126,"count":2,"type":"MAT4"}}],
        "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0,"JOINTS_0":1,"WEIGHTS_0":2}},"indices":3}}]}},
                  {{"primitives":[{{"attributes":{{"POSITION":0,"JOINTS_0":1,"WEIGHTS_0":2}},"indices":3}}]}}],
        "skins":[{{"joints":[0,1],"inverseBindMatrices":4}},{{"joints":[1,0],"inverseBindMatrices":5}}],
        "nodes":[{{"name":"Root","children":[1]}},{{"name":"JointB"}},
                 {{"name":"MeshA","mesh":0,"skin":0}},{{"name":"MeshB","mesh":1,"skin":1}}]}}"#,
        bin.len(),
        views.join(",")
    );
    glb_container(&json, &bin)
}

/// Writes `bytes` as `name` below `dir` and returns the full path.
pub(crate) fn write(dir: &tempfile::TempDir, name: &str, bytes: &[u8]) -> String {
    let path = dir.path().join(name);
    std::fs::write(&path, bytes).unwrap();
    path.to_string_lossy().into_owned()
}

/// `nodes` are the JSON objects of the hierarchy; a node with `"mesh":0` carries an unskinned
/// triangle at (0,0,0), (1,0,0), (0,1,0) in its own space.
pub(crate) fn rigid_glb(nodes: &str) -> Vec<u8> {
    let mut bin: Vec<u8> = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect();
    let positions_length = bin.len();
    bin.extend([0_u16, 1, 2].into_iter().flat_map(u16::to_le_bytes));
    let indices_length = bin.len() - positions_length;
    bin.resize(bin.len().next_multiple_of(4), 0);
    let json = format!(
        r#"{{"asset":{{"version":"2.0"}},
        "buffers":[{{"byteLength":{length}}}],
        "bufferViews":[
            {{"buffer":0,"byteOffset":0,"byteLength":{positions_length}}},
            {{"buffer":0,"byteOffset":{positions_length},"byteLength":{indices_length}}}],
        "accessors":[
            {{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]}},
            {{"bufferView":1,"componentType":5123,"count":3,"type":"SCALAR"}}],
        "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"indices":1}}]}}],
        "nodes":[{nodes}]}}"#,
        length = bin.len(),
    );
    glb_container(&json, &bin)
}
