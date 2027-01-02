//! The `OPENFO4_DIAG` grammar.

use std::collections::HashSet;

use crate::diag::spec::{WindowSettings, default_native_set};
use crate::diag::{DiagnosticsConfig, NativeName, banner};

const DEFAULT_NATIVES: [&str; 9] = [
    "ObjectReference.AddItem",
    "ObjectReference.RemoveItem",
    "ObjectReference.RemoveAllItems",
    "Actor.EquipItem",
    "Actor.UnequipItem",
    "ImageSpaceModifier.Apply",
    "Actor.PlayIdle",
    "MusicType.Add",
    "MusicType.Remove",
];

fn parse(text: &str) -> Result<DiagnosticsConfig, String> {
    text.parse::<DiagnosticsConfig>()
        .map_err(|error| error.to_string())
}

fn window(every: u32, cap_seconds: f32) -> WindowSettings {
    WindowSettings { every, cap_seconds }
}

fn natives(names: &[(&str, &str)]) -> std::collections::BTreeSet<NativeName> {
    names
        .iter()
        .map(|(script, function)| NativeName::new(script, function))
        .collect()
}

#[test]
fn an_empty_value_enables_nothing() {
    assert_eq!(parse(""), Ok(DiagnosticsConfig::default()));
    assert_eq!(banner(&DiagnosticsConfig::default()), "");
}

#[test]
fn bare_natives_is_the_default_set() {
    let expected: HashSet<String> = DEFAULT_NATIVES.iter().map(ToString::to_string).collect();

    let names = parse("natives").map(|config| {
        config.natives.map(|set| {
            set.iter()
                .map(ToString::to_string)
                .collect::<HashSet<String>>()
        })
    });

    assert_eq!(names, Ok(Some(expected)));
    assert_eq!(default_native_set().len(), DEFAULT_NATIVES.len());
}
#[test]
fn a_native_list_replaces_the_default_set_and_ignores_case() {
    let expected = Some(natives(&[("Bag", "Put"), ("Bag", "Take")]));

    assert_eq!(
        parse("natives=Bag.Put+Bag.Take").map(|config| config.natives),
        Ok(expected)
    );
    assert_eq!(
        parse("natives=bag.PUT"),
        parse("natives=Bag.Put"),
        "names compare ASCII-case-insensitively"
    );
    assert_eq!(
        parse("NATIVES=bag.PUT").map(|config| config.natives),
        Ok(Some(natives(&[("Bag", "Put")])))
    );
}

#[test]
fn all_enables_every_channel_with_its_defaults() {
    assert_eq!(
        parse("all"),
        Ok(DiagnosticsConfig {
            natives: Some(default_native_set()),
            reveal: Some(window(1, 60.0)),
            view: Some(window(1, 180.0)),
            position: Some(window(1, 300.0)),
            pipboy_close: true,
            stages: true,
            quest_sound: true,
            activate: true,
            physics_contact: true,
        })
    );
    assert!(!default_native_set().is_empty());
}

#[test]
fn window_params_override_for_and_every_and_later_items_win() {
    assert_eq!(
        parse("view:every=3:for=40"),
        Ok(DiagnosticsConfig {
            view: Some(window(3, 40.0)),
            ..DiagnosticsConfig::default()
        })
    );
    assert_eq!(
        parse(" View , position:for=2.5 "),
        Ok(DiagnosticsConfig {
            view: Some(window(1, 180.0)),
            position: Some(window(1, 2.5)),
            ..DiagnosticsConfig::default()
        })
    );
    assert_eq!(
        parse("all,view:for=40").map(|config| config.view),
        Ok(Some(window(1, 40.0)))
    );
}

#[test]
fn an_invalid_value_names_the_offending_part() {
    for (value, token) in [
        ("bogus", "bogus"),
        ("view:every=0", "every=0"),
        ("view:every=x", "every=x"),
        ("view:for=0", "for=0"),
        ("view:for=abc", "for=abc"),
        ("view:for=nan", "for=nan"),
        ("natives=Bag", "Bag"),
        ("stages:every=2", "every=2"),
        ("reveal:tail=1", "tail=1"),
        ("view,,position", "view,,position"),
        ("1", "1"),
        ("stages=1", "stages=1"),
        ("stages+", "stages+"),
    ] {
        let text = match parse(value) {
            Ok(config) => format!("accepted as {config:?}"),
            Err(text) => text,
        };
        assert!(text.contains(token), "{value:?} gave {text:?}");
        assert!(!text.starts_with("accepted"), "{value:?} gave {text:?}");
    }
}

#[test]
fn the_banner_lists_every_resolved_setting_and_nothing_else() {
    assert_eq!(
        parse("natives=Bag.Put,view:for=40").map(|config| banner(&config)),
        Ok("diag: on: natives=Bag.Put, view:every=1:for=40".to_owned())
    );
    let all = parse("all").map(|config| banner(&config));
    let channels = [
        "natives=",
        "reveal:every=1:for=60",
        "view:every=1:for=180",
        "position:every=1:for=300",
        "pipboy-close",
        "stages",
        "quest-sound",
        "activate",
        "physics-contact",
    ];
    assert!(
        matches!(&all, Ok(text) if channels.iter().all(|channel| text.contains(channel))),
        "{all:?}"
    );
}

fn names_of(config: &DiagnosticsConfig) -> HashSet<String> {
    config
        .natives
        .iter()
        .flatten()
        .map(ToString::to_string)
        .collect()
}

fn default_names_and(extra: &[&str]) -> HashSet<String> {
    DEFAULT_NATIVES
        .iter()
        .chain(extra)
        .map(ToString::to_string)
        .collect()
}

#[test]
fn natives_plus_adds_to_the_default_set() {
    assert_eq!(
        parse("natives+=ObjectReference.PlayAnimation").map(|config| names_of(&config)),
        Ok(default_names_and(&["ObjectReference.PlayAnimation"]))
    );
    assert_eq!(
        parse("NATIVES+=bag.put+Bag.Take").map(|config| names_of(&config)),
        Ok(default_names_and(&["bag.put", "Bag.Take"]))
    );
}

#[test]
fn natives_plus_after_all_keeps_every_channel_and_adds_to_the_default_set() {
    let config = parse("all,natives+=Bag.Put");

    assert_eq!(
        config.as_ref().map(names_of),
        Ok(default_names_and(&["Bag.Put"]))
    );
    assert_eq!(
        config.map(|config| (config.view.is_some(), config.activate)),
        Ok((true, true))
    );
}

#[test]
fn natives_equals_still_replaces_the_default_set() {
    assert_eq!(
        parse("all,natives=Bag.Put").map(|config| names_of(&config)),
        Ok(HashSet::from(["Bag.Put".to_owned()]))
    );
}

#[test]
fn natives_equals_and_natives_plus_together_are_an_error_in_either_order() {
    for value in [
        "natives=Bag.Put,natives+=Bag.Take",
        "natives+=Bag.Take,natives=Bag.Put",
    ] {
        assert_eq!(
            parse(value),
            Err(format!(
                "natives= replaces the set and natives+= adds to it; they cannot be given together in \"{value}\""
            )),
            "{value}"
        );
    }
}

#[test]
fn natives_plus_names_an_invalid_list_and_the_banner_shows_the_resolved_set() {
    for (value, token) in [("natives+=Bag", "Bag"), ("natives+=", "\"\"")] {
        let text = match parse(value) {
            Ok(config) => format!("accepted as {config:?}"),
            Err(text) => text,
        };
        assert!(
            text.contains(token) && !text.starts_with("accepted"),
            "{value}: {text}"
        );
    }
    let banner = parse("natives+=Bag.Put").map(|config| banner(&config));
    assert!(
        matches!(&banner, Ok(text) if text.starts_with("diag: on: natives=")
            && default_names_and(&["Bag.Put"]).iter().all(|name| text.contains(name.as_str()))),
        "{banner:?}"
    );
}

#[test]
fn natives_plus_without_a_list_asks_for_one() {
    assert_eq!(
        parse("natives+"),
        Err("\"natives+\" needs a list: natives+=Script.Function+Script.Function".to_owned())
    );
}

#[test]
fn physics_contact_is_opt_in_and_plain() {
    use crate::diag::Channel;
    assert!(!DiagnosticsConfig::default().enabled(Channel::PhysicsContact));
    let config = parse("PHYSICS-CONTACT").unwrap();
    assert!(config.enabled(Channel::PhysicsContact));
    assert_eq!(banner(&config), "diag: on: physics-contact");
    assert!(parse("physics-contact=1").is_err());
    assert!(parse("physics-contact:every=1").is_err());
}
