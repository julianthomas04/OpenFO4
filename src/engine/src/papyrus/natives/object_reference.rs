//! `ObjectReference`: placed objects in the world.

use super::{NativeCall, NativeEntry, NativeError, NativeOutcome, done};
use crate::papyrus::effects::ScriptEffect;
use crate::papyrus::value::Value;

const SCRIPT: &str = "ObjectReference";

pub(super) const NATIVES: &[NativeEntry] = &[
    NativeEntry {
        script: SCRIPT,
        function: "Activate",
        call: activate,
    },
    NativeEntry {
        script: SCRIPT,
        function: "PlayAnimation",
        call: play_animation,
    },
    NativeEntry {
        script: SCRIPT,
        function: "PlayAnimationAndWait",
        call: play_animation_and_wait,
    },
    NativeEntry {
        script: SCRIPT,
        function: "GetBaseObject",
        call: get_base_object,
    },
    NativeEntry {
        script: SCRIPT,
        function: "HasDirectLOS",
        call: has_direct_los,
    },
    NativeEntry {
        script: SCRIPT,
        function: "Enable",
        call: enable,
    },
    NativeEntry {
        script: SCRIPT,
        function: "Disable",
        call: disable,
    },
    NativeEntry {
        script: SCRIPT,
        function: "EnableNoWait",
        call: enable,
    },
    NativeEntry {
        script: SCRIPT,
        function: "DisableNoWait",
        call: disable,
    },
    NativeEntry {
        script: SCRIPT,
        function: "IsDisabled",
        call: is_disabled,
    },
    NativeEntry {
        script: SCRIPT,
        function: "GetLinkedRef",
        call: get_linked_ref,
    },
    NativeEntry {
        script: SCRIPT,
        function: "BlockActivation",
        call: block_activation,
    },
    NativeEntry {
        script: SCRIPT,
        function: "Is3DLoaded",
        call: is_3d_loaded,
    },
    NativeEntry {
        script: SCRIPT,
        function: "SetDestroyed",
        call: set_destroyed,
    },
    NativeEntry {
        script: SCRIPT,
        function: "IsDestroyed",
        call: is_destroyed,
    },
    NativeEntry {
        script: SCRIPT,
        function: "IsFurnitureInUse",
        call: is_furniture_in_use,
    },
];

/// `bool Activate(ObjectReference akActivator, bool abDefaultProcessingOnly = false)`
///
/// ASSUMED: returns true; whether the activation succeeds is the host's to decide.
fn activate(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let target = call.self_identity()?;
    let activator = call.object(0)?.map(|object| call.identity(object));
    let default_processing_only = call.bool(1)?;
    call.emit(ScriptEffect::Activate {
        target,
        activator,
        default_processing_only,
    });
    Ok(NativeOutcome::Return(Value::Bool(true)))
}

/// `bool PlayAnimation(string asAnimation)`
///
/// ASSUMED: returns true; the host reports no failure back.
fn play_animation(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let target = call.self_identity()?;
    let name = call.string(0)?;
    call.emit(ScriptEffect::PlayAnimation { target, name });
    Ok(NativeOutcome::Return(Value::Bool(true)))
}

/// `bool PlayAnimationAndWait(string asAnimation, string asEventName)`, latent: the script
/// resumes once the host completes the call, with true when the event came and false when the
/// animation could not be started or the reference went away while it played (the documented
/// results). The host always completes it; see `ScriptLink`'s animation waits.
fn play_animation_and_wait(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let target = call.self_identity()?;
    let name = call.string(0)?;
    let event = call.string(1)?;
    let token = call.latent_token;
    let caller = call.caller_name();
    call.emit(ScriptEffect::PlayAnimationAndWait {
        target,
        name,
        event,
        token,
        caller,
    });
    Ok(NativeOutcome::Host(token))
}

/// `bool HasDirectLOS(ObjectReference akTarget, string asSourceNode = "", string asTargetNode =
/// "")`: whether nothing solid lies between this reference and the target, the host's call.
///
/// ASSUMED: it is geometry only, with no field of view, and a named node is not looked up: the
/// line runs between the references themselves, and a name is logged once. A None target is not
/// seen.
fn has_direct_los(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let source = call.self_identity()?;
    let Some(target) = call.object(0)?.map(|object| call.identity(object)) else {
        return Ok(NativeOutcome::Return(Value::Bool(false)));
    };
    for (index, node) in [call.string(1)?, call.string(2)?].into_iter().enumerate() {
        if !node.is_empty() {
            let which = if index == 0 { "source" } else { "target" };
            crate::utils::warn_once(&format!("los-node:{node}"), || {
                format!(
                    "HasDirectLOS: the {which} node {node:?} is not looked up, the references themselves are used"
                )
            });
        }
    }
    let seen = call.quests.has_direct_los(&source, &target);
    Ok(NativeOutcome::Return(Value::Bool(seen)))
}

/// `Enable(bool abFadeIn = false)`, and `EnableNoWait(bool abFadeIn = false)`, which is documented
/// as `Enable` without waiting for the 3D to load.
///
/// ASSUMED: `Enable` is not latent either; the script continues before the host has applied the
/// change.
fn enable(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    set_enabled(call, true)
}

/// `Disable(bool abFadeOut = false)` and `DisableNoWait(bool abFadeOut = false)`; see [`enable`].
fn disable(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    set_enabled(call, false)
}

fn set_enabled(call: &mut NativeCall<'_>, enabled: bool) -> Result<NativeOutcome, NativeError> {
    let target = call.self_identity()?;
    call.emit(ScriptEffect::SetEnabled { target, enabled });
    Ok(done())
}

/// `bool IsDisabled()`, counting an `Enable` or `Disable` made earlier in this run that the host
/// has not applied yet. The game implements `IsEnabled` in script on top of it.
fn is_disabled(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let form = call.self_identity()?;
    let pending = call.effects.iter().rev().find_map(|effect| match effect {
        ScriptEffect::SetEnabled { target, enabled } if *target == form => Some(*enabled),
        _ => None,
    });
    let enabled = pending.unwrap_or_else(|| call.host.is_enabled(&form));
    Ok(NativeOutcome::Return(Value::Bool(!enabled)))
}

/// `ObjectReference GetLinkedRef(Keyword apKeyword = None)`
fn get_linked_ref(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let form = call.self_identity()?;
    let keyword = call.object(0)?.map(|object| call.identity(object));
    let linked = call.host.linked_ref(&form, keyword.as_ref());
    Ok(NativeOutcome::Return(call.host_object(linked)))
}

/// `Form GetBaseObject()`: the base form of this reference as the host knows it; None for
/// a reference the host knows no base of.
fn get_base_object(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let form = call.self_identity()?;
    let base = call.host.base_object(&form);
    Ok(NativeOutcome::Return(call.host_object(base)))
}

/// `BlockActivation(bool abBlocked = true, bool abHideActivateText = false)`
fn block_activation(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let target = call.self_identity()?;
    let blocked = call.bool(0)?;
    let hide_text = call.bool(1)?;
    call.emit(ScriptEffect::BlockActivation {
        target,
        blocked,
        hide_text,
    });
    Ok(done())
}

/// `bool Is3DLoaded()`
fn is_3d_loaded(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let form = call.self_identity()?;
    Ok(NativeOutcome::Return(Value::Bool(
        call.host.is_3d_loaded(&form),
    )))
}

/// `SetDestroyed(bool abDestroyed = true)`
fn set_destroyed(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let target = call.self_identity()?;
    let destroyed = call.bool(0)?;
    call.emit(ScriptEffect::SetDestroyed { target, destroyed });
    Ok(done())
}

/// `bool IsDestroyed()`, counting a `SetDestroyed` made earlier in this run.
fn is_destroyed(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let form = call.self_identity()?;
    let pending = call.effects.iter().rev().find_map(|effect| match effect {
        ScriptEffect::SetDestroyed { target, destroyed } if *target == form => Some(*destroyed),
        _ => None,
    });
    let destroyed = pending.unwrap_or_else(|| call.host.is_destroyed(&form));
    Ok(NativeOutcome::Return(Value::Bool(destroyed)))
}

/// `bool IsFurnitureInUse(bool abIgnoreReserved = false)`
///
/// ASSUMED: reservations are not modelled, so `abIgnoreReserved` changes nothing; asking with it
/// set is logged once.
fn is_furniture_in_use(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let furniture = call.self_identity()?;
    let ignore_reserved = call.bool(0)?;
    if ignore_reserved {
        crate::utils::warn_once("furniture-ignore-reserved", || {
            "IsFurnitureInUse: reservations are not modelled, abIgnoreReserved changes nothing"
                .to_owned()
        });
    }
    Ok(NativeOutcome::Return(Value::Bool(
        call.host.is_furniture_in_use(&furniture),
    )))
}
