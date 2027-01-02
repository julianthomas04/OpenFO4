use std::collections::HashMap;

use rusqlite::Connection;

use super::rows::{DefaultObjectSlot, collect_rows, default_object_slot};
use super::schema;

const CATEGORY_SLOT: &str = "DDSC";
const MODEL_3D_SLOT: &str = "DOP2";

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum VoiceFileError {
    #[error("voice type {0} is not in the database")]
    UnknownVoiceType(String),
    #[error("voice type {0} has no voice folder")]
    VoiceTypeWithoutFolder(String),
    #[error("no voice file for INFO {info}, response {response_number}, voice type {voice_type}")]
    NoVoiceFile {
        info: String,
        voice_type: String,
        response_number: u8,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct LineKey {
    info: String,
    folder: String,
    response_number: u32,
}

impl LineKey {
    fn new(info: &str, folder: &str, response_number: u32) -> Self {
        Self {
            info: info.to_ascii_uppercase(),
            folder: folder.to_ascii_lowercase(),
            response_number,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VoiceFiles {
    file_keys: HashMap<LineKey, String>,
    folders: HashMap<String, Option<String>>,
}

impl VoiceFiles {
    pub(crate) fn from_connection(conn: &Connection) -> anyhow::Result<Self> {
        schema::require_voice_files(conn)?;
        let folders = collect_rows(conn, "SELECT form_key, editor_id FROM voice_types", |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
        })?
        .into_iter()
        .map(|(key, folder)| (key.to_ascii_uppercase(), folder))
        .collect();
        let rows = collect_rows(
            conn,
            "SELECT info, voice_type, response_number, file_key FROM voice_files",
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, String>(3)?,
                ))
            },
        )?;
        let mut file_keys = HashMap::with_capacity(rows.len());
        for (info, folder, response, file_key) in rows {
            let response = u32::try_from(response).map_err(|_| {
                anyhow::anyhow!(
                    "voice_files row of {file_key}: response_number {response} is out of range"
                )
            })?;
            file_keys.insert(LineKey::new(&info, &folder, response), file_key);
        }
        Ok(Self { file_keys, folders })
    }

    pub fn file_key(
        &self,
        info: &str,
        voice_type: &str,
        response_number: u8,
    ) -> Result<&str, VoiceFileError> {
        let folder = self
            .folders
            .get(&voice_type.to_ascii_uppercase())
            .ok_or_else(|| VoiceFileError::UnknownVoiceType(voice_type.to_owned()))?
            .as_deref()
            .ok_or_else(|| VoiceFileError::VoiceTypeWithoutFolder(voice_type.to_owned()))?;
        self.file_keys
            .get(&LineKey::new(info, folder, u32::from(response_number)))
            .map(String::as_str)
            .ok_or_else(|| VoiceFileError::NoVoiceFile {
                info: info.to_owned(),
                voice_type: voice_type.to_owned(),
                response_number,
            })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VoicePlaybackDefaults {
    pub category: String,
    pub output_model_3d: String,
}

impl VoicePlaybackDefaults {
    fn from_connection(conn: &Connection) -> anyhow::Result<Self> {
        Ok(Self {
            category: required_slot(conn, CATEGORY_SLOT)?,
            output_model_3d: required_slot(conn, MODEL_3D_SLOT)?,
        })
    }
}

fn required_slot(conn: &Connection, slot: &str) -> anyhow::Result<String> {
    match default_object_slot(conn, slot)? {
        DefaultObjectSlot::Target(target) => Ok(target),
        DefaultObjectSlot::Absent => anyhow::bail!("default_object_slots has no {slot} slot"),
        DefaultObjectSlot::Empty => anyhow::bail!("the default object slot {slot} names nothing"),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceLineData {
    pub files: VoiceFiles,
    pub defaults: VoicePlaybackDefaults,
}

impl VoiceLineData {
    pub(crate) fn from_connection(conn: &Connection) -> anyhow::Result<Self> {
        Ok(Self {
            files: VoiceFiles::from_connection(conn)?,
            defaults: VoicePlaybackDefaults::from_connection(conn)?,
        })
    }
}

#[cfg(test)]
#[path = "voice_files_tests.rs"]
pub(crate) mod tests;
