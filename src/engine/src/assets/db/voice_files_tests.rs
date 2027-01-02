use super::*;

pub(crate) fn voice_tables(conn: &Connection) {
    conn.execute_batch(
        "CREATE TABLE voice_types (form_key TEXT, editor_id TEXT);
         CREATE TABLE voice_files (info TEXT, voice_type TEXT, response_number INTEGER, file_key TEXT);
         CREATE TABLE default_object_slots (slot TEXT, target TEXT);
         INSERT INTO voice_types VALUES ('speaker-key', 'NeutralFolder');
         INSERT INTO voice_files VALUES
             ('info-key', 'NeutralFolder', 2, 'clip-a'),
             ('info-key', 'NeutralFolder', 3, 'clip-b');
         INSERT INTO default_object_slots VALUES
             ('DDSC', 'mix-category'), ('DOP2', 'spatial-model'), ('DOP3', 'flat-model');",
    )
    .unwrap();
}

fn voice_db() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    voice_tables(&conn);
    conn
}

#[test]
fn a_response_is_found_by_info_voice_type_form_key_and_response_number() {
    let files = VoiceFiles::from_connection(&voice_db()).unwrap();

    assert_eq!(files.file_key("info-key", "speaker-key", 2), Ok("clip-a"));
    assert_eq!(files.file_key("info-key", "speaker-key", 3), Ok("clip-b"));
    assert!(matches!(
        files.file_key("other-info", "speaker-key", 2),
        Err(VoiceFileError::NoVoiceFile { .. })
    ));
}

#[test]
fn names_are_compared_ignoring_case() {
    let conn = voice_db();
    conn.execute("UPDATE voice_files SET voice_type = lower(voice_type)", [])
        .unwrap();
    let files = VoiceFiles::from_connection(&conn).unwrap();

    assert_eq!(files.file_key("INFO-KEY", "SPEAKER-KEY", 2), Ok("clip-a"));
}

#[test]
fn a_negative_response_number_is_an_error_naming_the_file() {
    let conn = voice_db();
    conn.execute(
        "UPDATE voice_files SET response_number = -1 WHERE file_key = 'clip-a'",
        [],
    )
    .unwrap();

    assert!(
        matches!(VoiceFiles::from_connection(&conn), Err(error) if error.to_string().contains("clip-a"))
    );
}

#[test]
fn the_defaults_are_the_targets_of_the_default_object_slots() {
    let data = VoiceLineData::from_connection(&voice_db()).unwrap();

    assert_eq!(
        data.defaults,
        VoicePlaybackDefaults {
            category: "mix-category".into(),
            output_model_3d: "spatial-model".into(),
        }
    );
}

#[test]
fn unused_listener_slot_does_not_disable_voice_data() {
    for query in [
        "DELETE FROM default_object_slots WHERE slot = 'DOP3'",
        "UPDATE default_object_slots SET target = NULL WHERE slot = 'DOP3'",
        "UPDATE default_object_slots SET target = X'00' WHERE slot = 'DOP3'",
    ] {
        let conn = voice_db();
        conn.execute(query, []).unwrap();

        assert!(VoiceLineData::from_connection(&conn).is_ok());
    }
}

#[test]
fn a_default_object_slot_that_is_absent_or_names_nothing_is_an_error_naming_the_slot() {
    let conn = voice_db();
    conn.execute(
        "UPDATE default_object_slots SET target = NULL WHERE slot = 'DOP2'",
        [],
    )
    .unwrap();
    assert!(
        matches!(VoiceLineData::from_connection(&conn), Err(error) if error.to_string().contains("DOP2"))
    );

    conn.execute("DELETE FROM default_object_slots WHERE slot = 'DOP2'", [])
        .unwrap();
    assert!(
        matches!(VoiceLineData::from_connection(&conn), Err(error) if error.to_string().contains("DOP2"))
    );
}
