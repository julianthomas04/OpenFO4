//! `InputEnableLayer`: one layer of the player's input switches. Every layer switches off the
//! controls it names, and a control is off while any live layer has it off; the combination goes
//! to the host as `ScriptEffect::SetDisabledControls`. A layer ends when a script deletes it or
//! when nothing names it any more (`Machine::release_unreferenced_layers`).
//!
//! Behaviour as the Creation Kit wiki documents it
//! (<https://falloutck.uesp.net/wiki/InputEnableLayer_Script>):
//! - `Is<Control>Enabled` answers for this layer alone, not for the combination of all layers
//!   (`IsMovementEnabled - InputEnableLayer`);
//! - `Reset` clears every disable of this layer and keeps the layer (`Reset - InputEnableLayer`);
//! - a false argument of `DisablePlayerControls` leaves its control as it is.
//!
//! ASSUMED, the wiki pages give no more than "enables or disables": `Enable<Control>(abEnable)`
//! switches the control back on for `true` and off for `false`.
use super::{NativeCall, NativeEntry, NativeError, NativeOutcome, done};
use crate::papyrus::controls::{ControlSet, PlayerControl};
use crate::papyrus::object::FormHandle;
use crate::papyrus::value::{ObjectValue, Value};

const SCRIPT: &str = "InputEnableLayer";

/// The controls `DisablePlayerControls` and `EnablePlayerControls` take as arguments, in the
/// order of their parameters.
const PLAYER_CONTROLS_PARAMETERS: [PlayerControl; 11] = [
    PlayerControl::Movement,
    PlayerControl::Fighting,
    PlayerControl::CamSwitch,
    PlayerControl::Looking,
    PlayerControl::Sneaking,
    PlayerControl::Menu,
    PlayerControl::Activate,
    PlayerControl::JournalTabs,
    PlayerControl::Vats,
    PlayerControl::Favorites,
    PlayerControl::Running,
];

/// The natives `Enable<Control>` and `Is<Control>Enabled` of one control.
macro_rules! control_natives {
    ($control:ident, $enable_fn:ident, $is_enabled_fn:ident) => {
        fn $enable_fn(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
            enable(call, PlayerControl::$control)
        }
        fn $is_enabled_fn(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
            is_enabled(call, PlayerControl::$control)
        }
    };
}

control_natives!(Activate, enable_activate, is_activate_enabled);
control_natives!(Vats, enable_vats, is_vats_enabled);
control_natives!(CamSwitch, enable_cam_switch, is_cam_switch_enabled);
control_natives!(FastTravel, enable_fast_travel, is_fast_travel_enabled);
control_natives!(Favorites, enable_favorites, is_favorites_enabled);
control_natives!(Fighting, enable_fighting, is_fighting_enabled);
control_natives!(JournalTabs, enable_journal, is_journal_enabled);
control_natives!(Jumping, enable_jumping, is_jumping_enabled);
control_natives!(Looking, enable_looking, is_looking_enabled);
control_natives!(Menu, enable_menu, is_menu_enabled);
control_natives!(Movement, enable_movement, is_movement_enabled);
control_natives!(Running, enable_running, is_running_enabled);
control_natives!(Sprinting, enable_sprinting, is_sprinting_enabled);
control_natives!(ZKey, enable_z_key, is_z_key_enabled);
control_natives!(Sneaking, enable_sneaking, is_sneaking_enabled);

macro_rules! entry {
    ($function:literal, $call:ident) => {
        NativeEntry {
            script: SCRIPT,
            function: $function,
            call: $call,
        }
    };
}

pub(super) const NATIVES: &[NativeEntry] = &[
    entry!("Create", create),
    entry!("Delete", delete),
    entry!("Reset", reset),
    entry!("DisablePlayerControls", disable_player_controls),
    entry!("EnablePlayerControls", enable_player_controls),
    entry!("EnableActivate", enable_activate),
    entry!("IsActivateEnabled", is_activate_enabled),
    entry!("EnableVATS", enable_vats),
    entry!("IsVATSEnabled", is_vats_enabled),
    entry!("EnableCamSwitch", enable_cam_switch),
    entry!("IsCamSwitchEnabled", is_cam_switch_enabled),
    entry!("EnableFastTravel", enable_fast_travel),
    entry!("IsFastTravelEnabled", is_fast_travel_enabled),
    entry!("EnableFavorites", enable_favorites),
    entry!("IsFavoritesEnabled", is_favorites_enabled),
    entry!("EnableFighting", enable_fighting),
    entry!("IsFightingEnabled", is_fighting_enabled),
    entry!("EnableJournal", enable_journal),
    entry!("IsJournalEnabled", is_journal_enabled),
    entry!("EnableJumping", enable_jumping),
    entry!("IsJumpingEnabled", is_jumping_enabled),
    entry!("EnableLooking", enable_looking),
    entry!("IsLookingEnabled", is_looking_enabled),
    entry!("EnableMenu", enable_menu),
    entry!("IsMenuEnabled", is_menu_enabled),
    entry!("EnableMovement", enable_movement),
    entry!("IsMovementEnabled", is_movement_enabled),
    entry!("EnableRunning", enable_running),
    entry!("IsRunningEnabled", is_running_enabled),
    entry!("EnableSprinting", enable_sprinting),
    entry!("IsSprintingEnabled", is_sprinting_enabled),
    entry!("EnableZKey", enable_z_key),
    entry!("IsZKeyEnabled", is_z_key_enabled),
    entry!("EnableSneaking", enable_sneaking),
    entry!("IsSneakingEnabled", is_sneaking_enabled),
];

/// `InputEnableLayer Create()` (global): a layer with every control on.
#[allow(
    clippy::unnecessary_wraps,
    reason = "every native has the signature of the native table"
)]
fn create(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let world = &mut *call.world;
    let layer = world.input_layers.create(&mut world.forms);
    Ok(NativeOutcome::Return(Value::Object(ObjectValue {
        form: layer,
        instance: None,
    })))
}

/// `Delete()`: ends the layer; its controls are on again.
fn delete(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let layer = self_layer(call)?;
    if call.world.input_layers.delete(layer) {
        Ok(done())
    } else {
        Err(NativeError::LayerGone)
    }
}

/// `Reset()`
fn reset(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    change_layer(call, |_| ControlSet::NONE)
}

/// `DisablePlayerControls(bool abMovement, bool abFighting, bool abCamSwitch, bool abLooking,
/// bool abSneaking, bool abMenu, bool abActivate, bool abJournalTabs, bool abVATS,
/// bool abFavorites, bool abRunning)`: switches off the controls whose argument is true.
fn disable_player_controls(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let named = named_controls(call)?;
    change_layer(call, |off| off.union(named))
}

/// `EnablePlayerControls(...)`, the parameters of `DisablePlayerControls`: switches on the
/// controls whose argument is true.
fn enable_player_controls(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let named = named_controls(call)?;
    change_layer(call, |off| off.minus(named))
}

/// `Enable<Control>(bool abEnable)`
fn enable(call: &mut NativeCall<'_>, control: PlayerControl) -> Result<NativeOutcome, NativeError> {
    let enabled = call.bool(0)?;
    change_layer(call, |off| {
        if enabled {
            off.without(control)
        } else {
            off.with(control)
        }
    })
}

/// `bool Is<Control>Enabled()`
fn is_enabled(
    call: &mut NativeCall<'_>,
    control: PlayerControl,
) -> Result<NativeOutcome, NativeError> {
    let off = layer_state(call)?;
    Ok(NativeOutcome::Return(Value::Bool(!off.contains(control))))
}

fn named_controls(call: &NativeCall<'_>) -> Result<ControlSet, NativeError> {
    let mut named = ControlSet::NONE;
    for (index, control) in PLAYER_CONTROLS_PARAMETERS.into_iter().enumerate() {
        if call.bool(index)? {
            named = named.with(control);
        }
    }
    Ok(named)
}

fn self_layer(call: &NativeCall<'_>) -> Result<FormHandle, NativeError> {
    Ok(call.self_object()?.form)
}

fn layer_state(call: &NativeCall<'_>) -> Result<ControlSet, NativeError> {
    call.world
        .input_layers
        .disabled_by(self_layer(call)?)
        .ok_or(NativeError::LayerGone)
}

fn change_layer(
    call: &mut NativeCall<'_>,
    change: impl FnOnce(ControlSet) -> ControlSet,
) -> Result<NativeOutcome, NativeError> {
    let layer = self_layer(call)?;
    if call.world.input_layers.update(layer, change) {
        Ok(done())
    } else {
        Err(NativeError::LayerGone)
    }
}

#[cfg(test)]
mod tests {
    use crate::papyrus::controls::{ControlSet, PlayerControl};
    use crate::papyrus::effects::ScriptEffect;
    use crate::papyrus::pex::Value as PexValue;
    use crate::papyrus::test_pex::{
        FunctionBuilder, ObjectBuilder, boolean, func, id, none, script,
    };
    use crate::papyrus::test_vm::{
        AMPLE_BUDGET, FunctionExt, Harness, REF, Scripts, identity, traces, wait,
    };

    /// The controls in the order of the parameters of `DisablePlayerControls`.
    const PARAMETER_ORDER: [PlayerControl; 11] = [
        PlayerControl::Movement,
        PlayerControl::Fighting,
        PlayerControl::CamSwitch,
        PlayerControl::Looking,
        PlayerControl::Sneaking,
        PlayerControl::Menu,
        PlayerControl::Activate,
        PlayerControl::JournalTabs,
        PlayerControl::Vats,
        PlayerControl::Favorites,
        PlayerControl::Running,
    ];

    /// The `Enable<name>` functions and the control each one switches.
    const SINGLE_CONTROLS: [(&str, PlayerControl); 15] = [
        ("Activate", PlayerControl::Activate),
        ("VATS", PlayerControl::Vats),
        ("CamSwitch", PlayerControl::CamSwitch),
        ("FastTravel", PlayerControl::FastTravel),
        ("Favorites", PlayerControl::Favorites),
        ("Fighting", PlayerControl::Fighting),
        ("Journal", PlayerControl::JournalTabs),
        ("Jumping", PlayerControl::Jumping),
        ("Looking", PlayerControl::Looking),
        ("Menu", PlayerControl::Menu),
        ("Movement", PlayerControl::Movement),
        ("Running", PlayerControl::Running),
        ("Sprinting", PlayerControl::Sprinting),
        ("ZKey", PlayerControl::ZKey),
        ("Sneaking", PlayerControl::Sneaking),
    ];

    const MOVEMENT: ControlSet = ControlSet::NONE.with(PlayerControl::Movement);
    const LOOKING: ControlSet = ControlSet::NONE.with(PlayerControl::Looking);

    /// `T` on an `ObjectReference` holding the layers `first` and `second` in variables, which
    /// keeps them alive after the stack that made them has ended.
    fn holder(on_init: FunctionBuilder) -> ObjectBuilder {
        script("T")
            .parent("ObjectReference")
            .variable("first", "InputEnableLayer", none())
            .variable("second", "InputEnableLayer", none())
            .function(on_init)
    }

    fn start(builder: ObjectBuilder) -> (Harness, Vec<ScriptEffect>) {
        let mut harness = Harness::new(Scripts::with_base_types().add(builder));
        harness.attach(REF, "T");
        let effects = harness.run();
        (harness, effects)
    }

    fn create(on_init: FunctionBuilder, layer: &str) -> FunctionBuilder {
        on_init.global_call("InputEnableLayer", "Create", layer, vec![])
    }

    fn call(
        on_init: FunctionBuilder,
        layer: &str,
        function: &str,
        args: Vec<PexValue>,
    ) -> FunctionBuilder {
        on_init.method(function, id(layer), "::nonevar", args)
    }

    /// The 11 arguments of `DisablePlayerControls`, true for the controls in `named`.
    fn player_controls(named: &[PlayerControl]) -> Vec<PexValue> {
        PARAMETER_ORDER
            .iter()
            .map(|control| boolean(named.contains(control)))
            .collect()
    }

    /// The sets the host was told were off, in order.
    fn told(effects: &[ScriptEffect]) -> Vec<ControlSet> {
        effects
            .iter()
            .filter_map(|effect| match effect {
                ScriptEffect::SetDisabledControls(disabled) => Some(*disabled),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn disable_player_controls_switches_off_the_controls_whose_argument_is_true() {
        for (index, control) in PARAMETER_ORDER.into_iter().enumerate() {
            let named: Vec<_> = (0..PARAMETER_ORDER.len())
                .map(|at| boolean(at == index))
                .collect();
            let body = call(
                create(func("OnInit"), "first"),
                "first",
                "DisablePlayerControls",
                named,
            );

            let (harness, effects) = start(holder(body));

            assert_eq!(
                told(&effects),
                [ControlSet::NONE.with(control)],
                "{control:?}"
            );
            assert_eq!(harness.vm.stats().errors, 0);
        }
    }

    #[test]
    fn enable_player_controls_switches_on_only_the_controls_whose_argument_is_true() {
        let all = PARAMETER_ORDER;
        let mut body = call(
            create(func("OnInit"), "first"),
            "first",
            "DisablePlayerControls",
            player_controls(&all),
        );
        body = call(
            body,
            "first",
            "EnablePlayerControls",
            player_controls(&[PlayerControl::Movement, PlayerControl::Menu]),
        );

        let (_, effects) = start(holder(body));

        let expected = ControlSet::of(all).minus(MOVEMENT.with(PlayerControl::Menu));
        assert_eq!(told(&effects), [expected]);
    }

    #[test]
    fn each_single_control_function_switches_its_own_control_and_its_query_answers_for_it() {
        for (name, control) in SINGLE_CONTROLS {
            let mut body = create(func("OnInit"), "first")
                .local("enabled", "Bool")
                .method(&format!("Is{name}Enabled"), id("first"), "enabled", vec![])
                .trace(id("enabled"));
            body = call(
                body,
                "first",
                &format!("Enable{name}"),
                vec![boolean(false)],
            )
            .method(&format!("Is{name}Enabled"), id("first"), "enabled", vec![])
            .trace(id("enabled"));

            let (harness, effects) = start(holder(body));

            assert_eq!(traces(&effects), ["True", "False"], "{name}");
            assert_eq!(told(&effects), [ControlSet::NONE.with(control)], "{name}");
            assert_eq!(harness.vm.stats().errors, 0, "{name}");
        }
    }

    #[test]
    fn reset_switches_every_control_of_the_layer_back_on() {
        let mut body = call(
            create(func("OnInit"), "first"),
            "first",
            "DisablePlayerControls",
            player_controls(&PARAMETER_ORDER),
        );
        body = call(body, "first", "Reset", vec![]);

        let (_, effects) = start(holder(body));

        assert_eq!(told(&effects), []);
    }

    #[test]
    fn a_control_stays_off_while_any_layer_has_it_off() {
        let mut body = create(create(func("OnInit"), "first"), "second");
        body = call(
            body,
            "first",
            "DisablePlayerControls",
            player_controls(&[PlayerControl::Movement]),
        );
        body = call(
            body,
            "second",
            "DisablePlayerControls",
            player_controls(&[PlayerControl::Movement, PlayerControl::Looking]),
        );
        body = call(
            wait(body, 1.0),
            "first",
            "EnablePlayerControls",
            player_controls(&[PlayerControl::Movement]),
        );
        body = call(
            wait(body, 1.0),
            "second",
            "EnableMovement",
            vec![boolean(true)],
        );
        body = call(wait(body, 1.0), "second", "Delete", vec![]);
        let (mut harness, first) = start(holder(body));

        let after_first_enables = harness.run_for(1.0, AMPLE_BUDGET);
        let after_second_enables = harness.run_for(1.0, AMPLE_BUDGET);
        let after_delete = harness.run_for(1.0, AMPLE_BUDGET);

        assert_eq!(told(&first), [MOVEMENT.union(LOOKING)]);
        assert_eq!(
            told(&after_first_enables),
            [],
            "the second layer still holds movement"
        );
        assert_eq!(told(&after_second_enables), [LOOKING]);
        assert_eq!(told(&after_delete), [ControlSet::NONE]);
        assert_eq!(harness.vm.stats().errors, 0);
    }

    #[test]
    fn using_a_deleted_layer_logs_an_error_and_the_script_goes_on() {
        let mut body = call(create(func("OnInit"), "first"), "first", "Delete", vec![]);
        body = call(
            body,
            "first",
            "DisablePlayerControls",
            player_controls(&[PlayerControl::Movement]),
        );
        body = body.trace(boolean(true));

        let (harness, effects) = start(holder(body));

        assert_eq!(traces(&effects), ["True"]);
        assert_eq!(told(&effects), []);
        assert_eq!(harness.vm.stats().errors, 1);
    }

    #[test]
    fn a_layer_only_a_finished_stack_named_ends_with_the_stack() {
        let mut body = func("OnInit")
            .local("layer", "InputEnableLayer")
            .global_call("InputEnableLayer", "Create", "layer", vec![]);
        body = call(
            body,
            "layer",
            "DisablePlayerControls",
            player_controls(&[PlayerControl::Movement]),
        );
        let (mut harness, first) = start(holder(wait(body, 1.0)));
        assert_eq!(told(&first), [MOVEMENT]);

        let later = harness.run_for(1.0, AMPLE_BUDGET);

        assert_eq!(told(&later), [ControlSet::NONE]);
    }

    #[test]
    fn a_layer_in_a_script_variable_lives_until_the_script_is_removed() {
        let body = call(
            create(func("OnInit"), "first"),
            "first",
            "DisablePlayerControls",
            player_controls(&[PlayerControl::Movement]),
        );
        let (mut harness, first) = start(holder(body));
        assert_eq!(told(&first), [MOVEMENT]);
        assert_eq!(
            told(&harness.run_for(5.0, AMPLE_BUDGET)),
            [],
            "the variable keeps it"
        );

        harness.vm.detach(&identity(REF));

        assert_eq!(told(&harness.run()), [ControlSet::NONE]);
    }

    #[test]
    fn the_standard_table_binds_every_function_of_the_layer() {
        let table = crate::papyrus::natives::NativeTable::standard();
        let single = SINGLE_CONTROLS
            .iter()
            .flat_map(|(name, _)| [format!("Enable{name}"), format!("Is{name}Enabled")]);
        let others = [
            "Create",
            "Delete",
            "Reset",
            "DisablePlayerControls",
            "EnablePlayerControls",
        ]
        .map(str::to_owned);
        for function in single.chain(others) {
            assert!(
                table
                    .get(&"InputEnableLayer".into(), &function.as_str().into())
                    .is_some(),
                "{function}"
            );
        }
    }
}
