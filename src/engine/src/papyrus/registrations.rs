//! Which script instances listen to the events of other objects: custom events a script sends
//! (`RegisterForCustomEvent`).

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use super::name::Name;
use super::object::{FormHandle, InstanceId};

/// The registries a script can listen through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Registry {
    Custom,
}

/// An event of one sender, by the sender's form and the event name.
type Source = (FormHandle, Name);

/// Listeners by sender and event, kept per registry.
///
/// ASSUMED: a repeated registration of one instance for one sender and event counts once, and
/// listeners hear an event in the order they first registered.
#[derive(Default)]
pub(crate) struct Registrations {
    listeners: HashMap<(Registry, Source), Vec<InstanceId>>,
    /// The sources each instance listens to, so a detach forgets them without a scan.
    by_listener: HashMap<InstanceId, Vec<(Registry, Source)>>,
}

impl Registrations {
    /// Registers `listener` for `event` of `sender`; nothing changes when it is registered
    /// already.
    pub fn listen(
        &mut self,
        registry: Registry,
        sender: FormHandle,
        event: &Name,
        listener: InstanceId,
    ) {
        let source = (sender, event.clone());
        let listeners = self
            .listeners
            .entry((registry, source.clone()))
            .or_default();
        if listeners.contains(&listener) {
            return;
        }
        listeners.push(listener);
        self.by_listener
            .entry(listener)
            .or_default()
            .push((registry, source));
    }

    /// Unregisters `listener` from `event` of `sender`; nothing changes when it was not
    /// registered.
    pub fn forget(
        &mut self,
        registry: Registry,
        sender: FormHandle,
        event: &Name,
        listener: InstanceId,
    ) {
        let key = (registry, (sender, event.clone()));
        let Some(sources) = self.by_listener.get_mut(&listener) else {
            return;
        };
        let Some(position) = sources.iter().position(|source| *source == key) else {
            return;
        };
        sources.swap_remove(position);
        if sources.is_empty() {
            self.by_listener.remove(&listener);
        }
        self.remove_listener(key, listener);
    }

    /// Unregisters `listener` from every source of the registries `registries` names.
    pub fn forget_all(&mut self, registries: &[Registry], listener: InstanceId) {
        let Some(sources) = self.by_listener.get_mut(&listener) else {
            return;
        };
        let (dropped, kept): (Vec<_>, Vec<_>) = std::mem::take(sources)
            .into_iter()
            .partition(|(registry, _)| registries.contains(registry));
        if kept.is_empty() {
            self.by_listener.remove(&listener);
        } else {
            *sources = kept;
        }
        for key in dropped {
            self.remove_listener(key, listener);
        }
    }

    /// The instances registered for `event` of `sender`, in registration order.
    pub fn listeners(&self, registry: Registry, sender: FormHandle, event: &Name) -> &[InstanceId] {
        self.listeners
            .get(&(registry, (sender, event.clone())))
            .map_or(&[], Vec::as_slice)
    }

    fn remove_listener(&mut self, key: (Registry, Source), listener: InstanceId) {
        let Entry::Occupied(mut entry) = self.listeners.entry(key) else {
            return;
        };
        entry.get_mut().retain(|id| *id != listener);
        if entry.get().is_empty() {
            entry.remove();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Registrations, Registry};
    use crate::papyrus::name::Name;
    use crate::papyrus::object::{FormHandle, InstanceId};

    const SENDER: FormHandle = FormHandle::for_tests(0);

    fn event() -> Name {
        Name::new("sender_Event")
    }

    fn listener(index: u32) -> InstanceId {
        InstanceId::for_tests(index)
    }

    #[test]
    fn listeners_hear_in_registration_order_and_a_repeated_registration_counts_once() {
        let mut registrations = Registrations::default();
        for index in [2, 1, 2] {
            registrations.listen(Registry::Custom, SENDER, &event(), listener(index));
        }

        assert_eq!(
            registrations.listeners(Registry::Custom, SENDER, &Name::new("SENDER_event")),
            [listener(2), listener(1)]
        );
    }

    #[test]
    fn a_forgotten_listener_no_longer_hears_and_others_keep_their_order() {
        let mut registrations = Registrations::default();
        for index in [1, 2, 3] {
            registrations.listen(Registry::Custom, SENDER, &event(), listener(index));
        }

        registrations.forget(Registry::Custom, SENDER, &event(), listener(2));
        registrations.forget_all(&[Registry::Custom], listener(3));

        assert_eq!(
            registrations.listeners(Registry::Custom, SENDER, &event()),
            [listener(1)]
        );
    }
}
