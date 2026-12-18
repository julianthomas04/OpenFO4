//! `Alias` and its three kinds: a reference alias holds one reference, a collection alias many, a
//! location alias one location. The quest system owns what they hold; a native asks it and
//! answers at once, so a read after a write in the same function sees the write.

use super::{NativeCall, NativeEntry, NativeError, NativeOutcome, acknowledge, answer};
use crate::papyrus::effects::QuestHostError;
use crate::papyrus::value::Value;

type NativeResult = Result<NativeOutcome, NativeError>;

natives! {
    "Alias"."GetOwningQuest" => get_owning_quest,
    "ReferenceAlias"."GetReference" => get_reference,
    "ReferenceAlias"."ForceRefTo" => force_ref_to,
    "ReferenceAlias"."Clear" => clear_reference,
    "ReferenceAlias"."ApplyToRef" => apply_to_ref,
    "ReferenceAlias"."RemoveFromRef" => remove_from_ref,
    "LocationAlias"."GetLocation" => get_location,
    "LocationAlias"."ForceLocationTo" => force_location_to,
    "LocationAlias"."Clear" => clear_location,
    "RefCollectionAlias"."GetCount" => get_count,
    "RefCollectionAlias"."GetAt" => get_at,
    "RefCollectionAlias"."Find" => find,
    "RefCollectionAlias"."AddRef" => add_ref,
    "RefCollectionAlias"."RemoveRef" => remove_ref,
    "RefCollectionAlias"."RemoveAll" => remove_all,
}

/// `Quest GetOwningQuest()`
fn get_owning_quest(call: &mut NativeCall<'_>) -> NativeResult {
    let alias = call.self_identity()?;
    let quest = call.quests.alias_owning_quest(&alias);
    answer(quest, |form| call.host_object(Some(form)))
}

/// `ObjectReference GetReference()`: None while the alias is empty.
fn get_reference(call: &mut NativeCall<'_>) -> NativeResult {
    let alias = call.self_identity()?;
    let reference = call.quests.ref_alias_reference(&alias);
    answer(reference, |form| call.host_object(form))
}

/// `ForceRefTo(ObjectReference akNewRef)`. None empties the alias, as `Clear` does.
fn force_ref_to(call: &mut NativeCall<'_>) -> NativeResult {
    let alias = call.self_identity()?;
    let result = match call.object(0)? {
        Some(object) => {
            let reference = call.reference_form(object);
            call.quests.ref_alias_force_ref_to(&alias, &reference)
        }
        None => call.quests.ref_alias_clear(&alias),
    };
    acknowledge(result)
}

/// `Clear()` of a reference alias.
fn clear_reference(call: &mut NativeCall<'_>) -> NativeResult {
    let alias = call.self_identity()?;
    acknowledge(call.quests.ref_alias_clear(&alias))
}

/// `ApplyToRef(ObjectReference akRef)`
fn apply_to_ref(call: &mut NativeCall<'_>) -> NativeResult {
    let alias = call.self_identity()?;
    let reference = call.some_object(0).map(|object| call.identity(object))?;
    acknowledge(call.quests.ref_alias_apply_to_ref(&alias, &reference))
}

/// `RemoveFromRef(ObjectReference akRef)`
fn remove_from_ref(call: &mut NativeCall<'_>) -> NativeResult {
    let alias = call.self_identity()?;
    let reference = call.some_object(0).map(|object| call.identity(object))?;
    acknowledge(call.quests.ref_alias_remove_from_ref(&alias, &reference))
}

/// `Location GetLocation()`: None while the alias is empty.
fn get_location(call: &mut NativeCall<'_>) -> NativeResult {
    let alias = call.self_identity()?;
    let location = call.quests.location_alias_location(&alias);
    answer(location, |form| call.host_object(form))
}

/// `ForceLocationTo(Location akNewLocation)`. None empties the alias, as `Clear` does.
fn force_location_to(call: &mut NativeCall<'_>) -> NativeResult {
    let alias = call.self_identity()?;
    let result = match call.object(0)? {
        Some(object) => {
            let location = call.identity(object);
            call.quests
                .location_alias_force_location_to(&alias, &location)
        }
        None => call.quests.location_alias_clear(&alias),
    };
    acknowledge(result)
}

/// `Clear()` of a location alias.
fn clear_location(call: &mut NativeCall<'_>) -> NativeResult {
    let alias = call.self_identity()?;
    acknowledge(call.quests.location_alias_clear(&alias))
}

/// `int GetCount()`
fn get_count(call: &mut NativeCall<'_>) -> NativeResult {
    let alias = call.self_identity()?;
    answer(call.quests.collection_count(&alias), Value::Int)
}

/// `ObjectReference GetAt(int aiIndex)`: an index outside the collection is an error, answered
/// with None.
fn get_at(call: &mut NativeCall<'_>) -> NativeResult {
    let alias = call.self_identity()?;
    let index = call.int(0)?;
    let reference = call.quests.collection_get_at(&alias, index);
    answer(reference, |form| call.host_object(Some(form)))
}

/// `int Find(ObjectReference akFindRef)`: -1 when the collection does not hold it, and -1 when
/// the quest system refuses the search, since no index was found.
fn find(call: &mut NativeCall<'_>) -> NativeResult {
    const NOT_FOUND: i32 = -1;
    let alias = call.self_identity()?;
    let reference = call.some_object(0).map(|object| call.identity(object))?;
    match call.quests.collection_find(&alias, &reference) {
        Ok(index) => Ok(NativeOutcome::Return(Value::Int(
            index.unwrap_or(NOT_FOUND),
        ))),
        Err(QuestHostError::Refused(reason)) => {
            tracing::debug!(%reason, "the quest system refused the search");
            Ok(NativeOutcome::Return(Value::Int(NOT_FOUND)))
        }
        Err(error) => Err(error.into()),
    }
}

/// `AddRef(ObjectReference akNewRef)`
fn add_ref(call: &mut NativeCall<'_>) -> NativeResult {
    let alias = call.self_identity()?;
    let reference = call
        .some_object(0)
        .map(|object| call.reference_form(object))?;
    acknowledge(call.quests.collection_add_ref(&alias, &reference))
}

/// `RemoveRef(ObjectReference akRemoveRef)`
fn remove_ref(call: &mut NativeCall<'_>) -> NativeResult {
    let alias = call.self_identity()?;
    let reference = call.some_object(0).map(|object| call.identity(object))?;
    acknowledge(call.quests.collection_remove_ref(&alias, &reference))
}

/// `RemoveAll()`
fn remove_all(call: &mut NativeCall<'_>) -> NativeResult {
    let alias = call.self_identity()?;
    acknowledge(call.quests.collection_remove_all(&alias))
}
