//! A tiny converted install in a temporary folder: database, collision manifest, sidecars and game
//! INI, laid out as the installer writes them.

use std::path::{Path, PathBuf};

use serde_json::json;

use crate::assets::AssetServer;
use crate::assets::db::test_support::database_file_with;
use crate::assets::layout::{ASSETS_DIR, MESHES_DIR, collision_manifest_path, data_dir};
use crate::assets::types::glb_key::glb_key;
use crate::rendering::game_settings::GameSettings;
use crate::rendering::test_support::FULL_INI;
use crate::sim::bake::physics_cache_dir;
use crate::sim::collision::manifest_key;

const BOX_SIDECAR: &str = r#"{"shapes":[{"type":"box","half_extents":[0.5,0.5,0.5]}]}"#;

/// A collision layer table whose fingerprint differs from the all-solid one, so static and
/// dynamic shapes of one mesh key apart as in a real install.
pub(crate) const PLAYER_LAYERS: &str = "
    INSERT INTO collision_layers (form_key, editor_id, layer_index, flags, collides_with) VALUES
        ('00C001:T.esm', 'L_CHARCONTROLLER', 30, 0, '[]'),
        ('00C002:T.esm', 'L_CHARBUMPER', 31, 0, '[]');
";

pub(crate) struct TestInstall {
    dir: tempfile::TempDir,
    asset_root: String,
}

impl TestInstall {
    /// `statements` fill the database, on the installer's schema. Every model in
    /// `collision_models` (a base record's model path, with whether its body is dynamic) gets a
    /// collision manifest row and a one-box sidecar.
    pub(crate) fn new(statements: &str, collision_models: &[(&str, bool)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let assets = dir.path().join(ASSETS_DIR);
        let asset_root = assets.to_str().unwrap().to_owned();
        let data = PathBuf::from(data_dir(&asset_root));
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(assets.join(MESHES_DIR)).unwrap();
        std::fs::write(data.join("Fallout4_Default.ini"), FULL_INI).unwrap();
        std::fs::write(data.join("Fallout4Prefs.ini"), "").unwrap();
        let install = Self { dir, asset_root };
        database_file_with(Path::new(&install.db_path()), statements);
        let mut manifest = serde_json::Map::new();
        for &(model, dynamic) in collision_models {
            let mesh = glb_key(model);
            let stem = mesh.strip_suffix(".glb").unwrap();
            std::fs::write(
                format!("{}/{stem}.col.json", install.asset_root),
                BOX_SIDECAR,
            )
            .unwrap();
            manifest.insert(manifest_key(&mesh), json!([u8::from(dynamic), null]));
        }
        std::fs::write(
            collision_manifest_path(&install.asset_root),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        install
    }

    pub(crate) fn asset_root(&self) -> &str {
        &self.asset_root
    }

    /// The folder holding `assets` and the engine's `cache`.
    pub(crate) fn install_root(&self) -> &Path {
        self.dir.path()
    }

    /// The minimal glTF of a weapon model at `model_path` (a base record's model path): one root
    /// node and no geometry.
    pub(crate) fn add_weapon_model(&self, model_path: &str) {
        let gltf = json!({
            "asset": {"version": "2.0"},
            "scenes": [{"nodes": [0]}],
            "nodes": [{"name": "Root"}],
        });
        std::fs::write(
            format!("{}/{}", self.asset_root, glb_key(model_path)),
            gltf.to_string(),
        )
        .unwrap();
    }

    pub(crate) fn db_path(&self) -> String {
        AssetServer::new(self.asset_root.clone()).db_path()
    }

    pub(crate) fn settings(&self) -> GameSettings {
        GameSettings::load(Path::new(&self.asset_root)).unwrap()
    }

    /// The collider blob files in the install's physics cache.
    pub(crate) fn blob_count(&self) -> usize {
        std::fs::read_dir(physics_cache_dir(&self.asset_root)).map_or(0, |entries| {
            entries
                .flatten()
                .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "colbin"))
                .count()
        })
    }
}
