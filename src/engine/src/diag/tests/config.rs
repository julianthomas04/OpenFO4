//! The switch: loading the environment value, the banner, the override and the writer.

use std::ffi::OsStr;

use crate::diag::test_support::{captured, infos, only, with_config};
use crate::diag::{
    Channel, DIAG_TARGET, DiagnosticsConfig, ENV_VAR, announce, emit_event, enabled, load,
};

#[test]
fn load_turns_raw_values_into_configs() {
    assert_eq!(load(None), DiagnosticsConfig::default());
    assert_eq!(load(Some(OsStr::new(""))), DiagnosticsConfig::default());
    assert_eq!(load(Some(OsStr::new("stages"))), only(Channel::Stages));

    let mut loaded = DiagnosticsConfig::default();
    let logged = captured(|| loaded = load(Some(OsStr::new("bogus"))));
    assert_eq!(loaded, DiagnosticsConfig::default());
    assert_eq!(logged.len(), 1, "{logged:?}");
    assert_eq!(logged[0].level, "WARN");
    assert!(logged[0].message.contains("bogus"), "{logged:?}");
    assert!(logged[0].message.contains(ENV_VAR), "{logged:?}");
}

#[cfg(windows)]
#[test]
fn a_value_that_is_not_unicode_is_off_with_a_warning() {
    use std::os::windows::ffi::OsStringExt;
    let raw = std::ffi::OsString::from_wide(&[0xD800]);

    let mut loaded = only(Channel::Stages);
    let logged = captured(|| loaded = load(Some(&raw)));

    assert_eq!(loaded, DiagnosticsConfig::default());
    assert_eq!(logged.len(), 1, "{logged:?}");
    assert_eq!(logged[0].level, "WARN");
    assert!(logged[0].message.contains(ENV_VAR), "{logged:?}");
}

#[test]
fn announce_logs_the_banner_when_on_and_nothing_when_off() {
    assert_eq!(
        infos(|| announce(&only(Channel::Stages))),
        ["diag: on: stages"]
    );
    assert_eq!(
        infos(|| announce(&DiagnosticsConfig::default())),
        Vec::<String>::new()
    );
}

#[test]
fn enabled_follows_the_override() {
    let _guard = with_config(only(Channel::Stages));

    assert!(enabled(Channel::Stages));
    assert!(!enabled(Channel::Activate));
}

#[test]
fn the_override_is_restored_when_its_guard_drops() {
    let outer = with_config(only(Channel::Stages));
    assert!(enabled(Channel::Stages));
    {
        let _inner = with_config(only(Channel::Activate));
        assert!(enabled(Channel::Activate));
        assert!(!enabled(Channel::Stages));
    }
    assert!(enabled(Channel::Stages), "the outer override is back");
    assert!(!enabled(Channel::Activate));
    drop(outer);
}

#[test]
fn emit_event_writes_one_info_line_on_the_diag_target_when_enabled() {
    let _guard = with_config(only(Channel::Stages));

    let logged = captured(|| emit_event(Channel::Stages, "stage: probe"));

    assert_eq!(logged.len(), 1, "{logged:?}");
    assert_eq!(logged[0].level, "INFO");
    assert_eq!(logged[0].message, "stage: probe");
    assert_eq!(DIAG_TARGET, "openfo4::diag");
}

#[test]
fn emit_event_is_silent_when_the_channel_is_off() {
    let _guard = with_config(only(Channel::Stages));

    assert_eq!(
        captured(|| emit_event(Channel::Activate, "activate: probe")),
        []
    );
}
