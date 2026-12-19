//! Which script instances listen to the events of other objects: custom events a script sends
//! (`RegisterForCustomEvent`), the engine's events of another form (`RegisterForRemoteEvent`)
//! and the animation events of a reference (`RegisterForAnimationEvent`).

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use super::name::Name;
use super::object::{FormHandle, InstanceId};

/// The registries a script can listen through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Registry {
    Custom,
    Remote,
    /// Animation events by the reference playing the animation and the event name; they go to
    /// the registrants only, never to the scripts of the reference.
    Animation,
}

impl Registry {
    pub const ALL: [Registry; 3] = [Self::Custom, Self::Remote, Self::Animation];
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
    /// Whether each remote source has listeners, for the sources that changed since the last
    /// [`Registrations::take_listen_changes`]; a source back where it was is dropped.
    listen_changes: HashMap<Source, bool>,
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
        let first = listeners.len() == 1;
        self.by_listener
            .entry(listener)
            .or_default()
            .push((registry, source.clone()));
        if first && registry == Registry::Remote {
            self.note_listen_change(source, true);
        }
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

    /// Unregisters every listener of the events of `sender` in `registry`.
    pub fn forget_sender(&mut self, registry: Registry, sender: FormHandle) {
        let registrations: Vec<(Source, InstanceId)> = self
            .listeners
            .iter()
            .filter(|((listened, (form, _)), _)| *listened == registry && *form == sender)
            .flat_map(|((_, source), listeners)| {
                listeners
                    .iter()
                    .map(move |&listener| (source.clone(), listener))
            })
            .collect();
        for ((form, event), listener) in registrations {
            self.forget(registry, form, &event, listener);
        }
    }

    /// The instances registered for `event` of `sender`, in registration order.
    pub fn listeners(&self, registry: Registry, sender: FormHandle, event: &Name) -> &[InstanceId] {
        self.listeners
            .get(&(registry, (sender, event.clone())))
            .map_or(&[], Vec::as_slice)
    }

    /// The remote sources that gained their first listener (`true`) or lost their last one
    /// (`false`) since the last call, each once with where it ended up.
    pub fn take_listen_changes(&mut self) -> Vec<(FormHandle, Name, bool)> {
        self.listen_changes
            .drain()
            .map(|((form, event), listened)| (form, event, listened))
            .collect()
    }

    fn remove_listener(&mut self, key: (Registry, Source), listener: InstanceId) {
        let Entry::Occupied(mut entry) = self.listeners.entry(key) else {
            return;
        };
        entry.get_mut().retain(|id| *id != listener);
        if !entry.get().is_empty() {
            return;
        }
        let ((registry, source), _) = entry.remove_entry();
        if registry == Registry::Remote {
            self.note_listen_change(source, false);
        }
    }

    /// A change is always to the opposite of the source's state at the last take or of the change
    /// before it, so a second change before the take undoes the first.
    fn note_listen_change(&mut self, source: Source, listened: bool) {
        match self.listen_changes.entry(source) {
            Entry::Occupied(entry) => {
                entry.remove();
            }
            Entry::Vacant(entry) => {
                entry.insert(listened);
            }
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
        assert_eq!(
            registrations.listeners(Registry::Remote, SENDER, &event()),
            []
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

    #[test]
    fn forget_all_leaves_the_other_registry_alone() {
        let mut registrations = Registrations::default();
        registrations.listen(Registry::Custom, SENDER, &event(), listener(1));
        registrations.listen(Registry::Remote, SENDER, &event(), listener(1));

        registrations.forget_all(&[Registry::Remote], listener(1));

        assert_eq!(
            registrations.listeners(Registry::Custom, SENDER, &event()),
            [listener(1)]
        );
        assert_eq!(
            registrations.listeners(Registry::Remote, SENDER, &event()),
            []
        );
    }

    #[test]
    fn listen_changes_report_the_first_and_last_remote_listener_once_each() {
        let mut registrations = Registrations::default();
        registrations.listen(Registry::Remote, SENDER, &event(), listener(1));
        registrations.listen(Registry::Remote, SENDER, &event(), listener(2));
        registrations.listen(Registry::Custom, SENDER, &event(), listener(3));
        assert_eq!(
            registrations.take_listen_changes(),
            [(SENDER, event(), true)]
        );

        registrations.forget(Registry::Remote, SENDER, &event(), listener(1));
        assert_eq!(registrations.take_listen_changes(), []);
        registrations.forget(Registry::Remote, SENDER, &event(), listener(2));
        assert_eq!(
            registrations.take_listen_changes(),
            [(SENDER, event(), false)]
        );
    }

    #[test]
    fn a_source_listened_and_forgotten_between_two_takes_reports_nothing() {
        let mut registrations = Registrations::default();
        registrations.listen(Registry::Remote, SENDER, &event(), listener(1));
        registrations.forget_all(&[Registry::Remote, Registry::Custom], listener(1));

        assert_eq!(registrations.take_listen_changes(), []);
    }
}
