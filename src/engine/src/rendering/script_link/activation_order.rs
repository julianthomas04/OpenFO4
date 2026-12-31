//! The order of an activation that reaches the scripts: they hear it first, and only a reference
//! they did not block then gets the engine's default action.

use super::Activation;
use crate::papyrus::HostIdentity;

pub(in crate::rendering::script_link) trait ActivationHost {
    fn script_verdict(&mut self, key: &str, activator: Option<&HostIdentity>) -> Activation;
    fn default_action(&mut self, key: &str, activator: Option<&str>);
}

pub(in crate::rendering::script_link) fn activate_then_default(
    host: &mut impl ActivationHost,
    key: &str,
    activator: Option<&HostIdentity>,
) {
    if host.script_verdict(key, activator) == Activation::Default {
        host.default_action(key, activator.map(|activator| activator.key.as_str()));
    }
}

pub(in crate::rendering::script_link) fn run_deferred_default(
    host: &mut impl ActivationHost,
    key: &str,
    activator: Option<&str>,
) {
    host.default_action(key, activator);
}
