//! The live `InputEnableLayer`s: each switches off the controls it names, and a control is off
//! while any live layer has it off.

use std::collections::{HashMap, HashSet};

use super::controls::ControlSet;
use super::effects::{HostForm, HostIdentity};
use super::object::{FormHandle, FormTable};

/// The native type of a layer, as its `.pex` names it.
pub(crate) const LAYER_TYPE: &str = "InputEnableLayer";
const KEY_PREFIX: &str = "inputenablelayer:";

#[derive(Default)]
pub(crate) struct InputLayers {
    /// The controls each live layer has off.
    layers: HashMap<FormHandle, ControlSet>,
    /// What the host was last told is off.
    published: ControlSet,
    created: u64,
}

impl InputLayers {
    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }

    /// A new layer with every control on, as a form of type [`LAYER_TYPE`].
    pub fn create(&mut self, forms: &mut FormTable) -> FormHandle {
        self.created += 1;
        let layer = HostForm {
            identity: HostIdentity {
                host_id: None,
                key: format!("{KEY_PREFIX}{}", self.created),
            },
            native_type: LAYER_TYPE.to_owned(),
        };
        let handle = forms.register(&layer, |_, _| true);
        self.layers.insert(handle, ControlSet::NONE);
        handle
    }

    /// The controls the layer has off; `None` for a layer that was deleted or never was one.
    pub fn disabled_by(&self, layer: FormHandle) -> Option<ControlSet> {
        self.layers.get(&layer).copied()
    }

    /// Changes the controls the layer has off; `false` for a layer that is gone.
    pub fn update(
        &mut self,
        layer: FormHandle,
        change: impl FnOnce(ControlSet) -> ControlSet,
    ) -> bool {
        let Some(disabled) = self.layers.get_mut(&layer) else {
            return false;
        };
        *disabled = change(*disabled);
        true
    }

    /// Ends the layer, switching its controls back on; `false` for a layer that is gone.
    pub fn delete(&mut self, layer: FormHandle) -> bool {
        self.layers.remove(&layer).is_some()
    }

    /// Ends every layer no script can reach any more; returns how many ended.
    pub fn retain_referenced(&mut self, referenced: &HashSet<FormHandle>) -> usize {
        let before = self.layers.len();
        self.layers.retain(|layer, _| referenced.contains(layer));
        before - self.layers.len()
    }

    /// The controls that are off: those any layer has off.
    pub fn disabled(&self) -> ControlSet {
        self.layers
            .values()
            .fold(ControlSet::NONE, |all, layer| all.union(*layer))
    }

    /// What is off now when it differs from what the host was last told.
    pub fn take_change(&mut self) -> Option<ControlSet> {
        let disabled = self.disabled();
        (disabled != self.published).then(|| {
            self.published = disabled;
            disabled
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::InputLayers;
    use crate::papyrus::controls::{ControlSet, PlayerControl};
    use crate::papyrus::object::FormTable;

    const MOVEMENT: ControlSet = ControlSet::NONE.with(PlayerControl::Movement);
    const LOOKING: ControlSet = ControlSet::NONE.with(PlayerControl::Looking);

    fn two_layers() -> (InputLayers, super::FormHandle, super::FormHandle) {
        let mut forms = FormTable::default();
        let mut layers = InputLayers::default();
        let first = layers.create(&mut forms);
        let second = layers.create(&mut forms);
        (layers, first, second)
    }

    #[test]
    fn a_new_layer_switches_nothing_off() {
        let (mut layers, first, _) = two_layers();

        assert_eq!(layers.disabled_by(first), Some(ControlSet::NONE));
        assert_eq!(layers.take_change(), None);
    }

    #[test]
    fn a_control_stays_off_while_any_layer_has_it_off() {
        let (mut layers, first, second) = two_layers();
        layers.update(first, |_| MOVEMENT.union(LOOKING));
        layers.update(second, |_| MOVEMENT);

        layers.update(first, |off| off.minus(MOVEMENT));

        assert_eq!(layers.disabled(), MOVEMENT.union(LOOKING));
        layers.update(second, |off| off.minus(MOVEMENT));
        assert_eq!(layers.disabled(), LOOKING);
    }

    #[test]
    fn deleting_a_layer_switches_its_controls_back_on_and_ends_it() {
        let (mut layers, first, second) = two_layers();
        layers.update(first, |_| MOVEMENT);
        layers.update(second, |_| LOOKING);

        assert!(layers.delete(first));

        assert_eq!(layers.disabled(), LOOKING);
        assert_eq!(layers.disabled_by(first), None);
        assert!(!layers.delete(first));
        assert!(!layers.update(first, |_| MOVEMENT));
    }

    #[test]
    fn layers_nobody_references_end_and_the_rest_stay() {
        let (mut layers, first, second) = two_layers();
        layers.update(first, |_| MOVEMENT);
        layers.update(second, |_| LOOKING);

        let ended = layers.retain_referenced(&HashSet::from([second]));

        assert_eq!(ended, 1);
        assert_eq!(layers.disabled(), LOOKING);
    }

    #[test]
    fn a_change_is_reported_once_and_only_when_the_combination_differs() {
        let (mut layers, first, second) = two_layers();
        layers.update(first, |_| MOVEMENT);
        assert_eq!(layers.take_change(), Some(MOVEMENT));
        assert_eq!(layers.take_change(), None);

        layers.update(second, |_| MOVEMENT);
        assert_eq!(layers.take_change(), None, "still off");

        layers.delete(first);
        layers.delete(second);
        assert_eq!(layers.take_change(), Some(ControlSet::NONE));
    }
}
