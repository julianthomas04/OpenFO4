//! What the scripts may ask about the world, and the per-reference state scripts change: enable
//! state, blocked activation, destruction.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::{PLAYER_REF, identity, player_form};
use crate::assets::db::scripts::{EnableChildren, LinkedRef};
use crate::papyrus::{HostForm, HostIdentity, HostView};
use crate::rendering::world_streamer::{CellScripts, EnableOverlay, native_type_of};
use crate::sim::{EntityId, refr_entity_id};

/// A placed reference the scripts know of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RefState {
    pub native_type: &'static str,
    pub initially_enabled: bool,
    /// The player activates it in the original (see `ScriptPlacement::activated`).
    pub activated: bool,
    /// Its cell is drawn.
    pub loaded: bool,
    /// Its 3D is in the world: its cell is drawn, it is enabled and nobody took it. `OnLoad`
    /// and `OnUnload` follow this, not the cell.
    pub drawn: bool,
    /// It got `OnCellAttach` for the current stay of its cell.
    pub cell_attached: bool,
    /// Its scripts are attached (for the rest of the session).
    pub attached: bool,
}

/// Counts for the developer menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WorldCounts {
    pub known: usize,
    pub loaded: usize,
    pub attached: usize,
    pub blocked: usize,
    pub destroyed: usize,
    pub enable_changes: usize,
}

pub(crate) struct ScriptWorld {
    refs: HashMap<String, RefState>,
    /// The key of every reference in `refs`, by entity.
    keys: HashMap<EntityId, String>,
    linked: HashMap<String, Vec<LinkedRef>>,
    enable_children: Arc<EnableChildren>,
    /// The enable state scripts set, by reference; mirrored into `overlay` for the cell loads.
    enabled: HashMap<String, bool>,
    overlay: EnableOverlay,
    /// Blocked references, with whether the activation text is hidden.
    blocked: HashMap<String, bool>,
    destroyed: HashSet<String>,
}

impl ScriptWorld {
    pub(crate) fn new(overlay: EnableOverlay) -> Self {
        Self {
            refs: HashMap::new(),
            keys: HashMap::new(),
            linked: HashMap::new(),
            enable_children: Arc::default(),
            enabled: overlay.snapshot().as_ref().clone(),
            overlay,
            blocked: HashMap::new(),
            destroyed: HashSet::new(),
        }
    }

    pub(crate) fn state(&self, key: &str) -> Option<&RefState> {
        self.refs.get(key)
    }

    pub(crate) fn counts(&self) -> WorldCounts {
        WorldCounts {
            known: self.refs.len(),
            loaded: self.refs.values().filter(|state| state.loaded).count(),
            attached: self.refs.values().filter(|state| state.attached).count(),
            blocked: self.blocked.len(),
            destroyed: self.destroyed.len(),
            enable_changes: self.enabled.len(),
        }
    }

    /// Learns the references of a drawn cell. Returns those a script disabled that the cell was
    /// loaded with anyway.
    pub(crate) fn cell_loaded(&mut self, cell: &CellScripts) -> Vec<String> {
        self.enable_children = Arc::clone(&cell.enable_children);
        for (key, links) in &cell.linked {
            self.linked.insert(key.clone(), links.clone());
        }
        let mut stale = Vec::new();
        for placement in &cell.placements {
            let state = self
                .refs
                .entry(placement.key.clone())
                .or_insert_with(|| RefState {
                    native_type: placement.native_type,
                    initially_enabled: placement.initially_enabled,
                    activated: placement.activated,
                    loaded: false,
                    drawn: false,
                    cell_attached: false,
                    attached: false,
                });
            state.loaded = true;
            self.keys
                .insert(refr_entity_id(&placement.key), placement.key.clone());
            if placement.initially_enabled && self.enabled.get(&placement.key) == Some(&false) {
                stale.push(placement.key.clone());
            }
        }
        stale
    }

    /// The key of a reference the scripts know, by its entity.
    pub(crate) fn key_of(&self, entity: EntityId) -> Option<&str> {
        self.keys.get(&entity).map(String::as_str)
    }

    pub(crate) fn state_mut(&mut self, key: &str) -> Option<&mut RefState> {
        self.refs.get_mut(key)
    }

    pub(crate) fn mark_attached(&mut self, key: &str) {
        if let Some(state) = self.refs.get_mut(key) {
            state.attached = true;
        }
    }

    pub(crate) fn loaded_keys(&self) -> Vec<String> {
        self.refs
            .iter()
            .filter(|(_, state)| state.loaded)
            .map(|(key, _)| key.clone())
            .collect()
    }

    /// The references left the world: the scripted ones are remembered unloaded, the others
    /// forgotten with their links.
    pub(crate) fn unload(&mut self, keys: &[String]) {
        for key in keys {
            let keep = match self.refs.get_mut(key) {
                Some(state) if state.attached => {
                    state.loaded = false;
                    state.drawn = false;
                    state.cell_attached = false;
                    true
                }
                _ => false,
            };
            if !keep {
                self.refs.remove(key);
                self.keys.remove(&refr_entity_id(key));
                self.linked.remove(key);
            }
        }
    }

    /// As a script set it this session, else as the data gives it; a reference the scripts never
    /// saw counts as enabled.
    pub(crate) fn is_enabled(&self, key: &str) -> bool {
        self.enabled.get(key).copied().unwrap_or_else(|| {
            self.refs
                .get(key)
                .is_none_or(|state| state.initially_enabled)
        })
    }

    pub(crate) fn is_destroyed(&self, key: &str) -> bool {
        self.destroyed.contains(key)
    }

    /// `Some(hide_text)` when activation is blocked.
    pub(crate) fn blocked(&self, key: &str) -> Option<bool> {
        self.blocked.get(key).copied()
    }

    pub(crate) fn set_blocked(&mut self, key: &str, blocked: bool, hide_text: bool) {
        if blocked {
            self.blocked.insert(key.to_owned(), hide_text);
        } else {
            self.blocked.remove(key);
        }
    }

    pub(crate) fn set_destroyed(&mut self, key: &str, destroyed: bool) {
        if destroyed {
            self.destroyed.insert(key.to_owned());
        } else {
            self.destroyed.remove(key);
        }
    }

    /// Enables or disables `key` and, through the enable-parent links, its children (an opposite
    /// child the other way) and theirs; every state set is kept for the session, also one that
    /// equals the data. Returns the references whose state changed, in order.
    pub(crate) fn set_enabled(&mut self, key: &str, enabled: bool) -> Vec<(String, bool)> {
        let mut changes = Vec::new();
        let mut recorded = Vec::new();
        let mut visited = HashSet::new();
        let mut pending = vec![(key.to_owned(), enabled)];
        while let Some((key, enabled)) = pending.pop() {
            if !visited.insert(key.clone()) {
                continue;
            }
            for child in self.enable_children.of(&key).iter().rev() {
                pending.push((child.child.clone(), enabled != child.opposite));
            }
            let changed = ScriptWorld::is_enabled(self, &key) != enabled;
            self.enabled.insert(key.clone(), enabled);
            recorded.push((key.clone(), enabled));
            if changed {
                changes.push((key, enabled));
            }
        }
        self.overlay.set_all(&recorded);
        changes
    }

    /// The form of a key as the scripts type it.
    pub(crate) fn host_form(&self, key: &str) -> HostForm {
        if key == PLAYER_REF {
            return player_form();
        }
        HostForm {
            identity: identity(key),
            native_type: self
                .refs
                .get(key)
                .map_or_else(|| native_type_of(None), |state| state.native_type)
                .to_owned(),
        }
    }
}

impl HostView for ScriptWorld {
    fn player(&self) -> Option<HostForm> {
        Some(player_form())
    }

    fn is_enabled(&self, form: &HostIdentity) -> bool {
        ScriptWorld::is_enabled(self, &form.key)
    }

    /// The first link of `form` with that keyword (or without one), typed by the target's record.
    fn linked_ref(&self, form: &HostIdentity, keyword: Option<&HostIdentity>) -> Option<HostForm> {
        let wanted = keyword.map(|keyword| keyword.key.as_str());
        let link = self
            .linked
            .get(&form.key)?
            .iter()
            .find(|link| link.keyword.as_deref() == wanted)?;
        Some(HostForm {
            identity: identity(&link.target),
            native_type: native_type_of(link.target_object_type.as_deref()).to_owned(),
        })
    }

    fn is_3d_loaded(&self, form: &HostIdentity) -> bool {
        self.refs.get(&form.key).is_some_and(|state| state.drawn)
    }

    /// The engine has no combat yet: nobody is ever in combat.
    fn is_in_combat(&self, _form: &HostIdentity) -> bool {
        false
    }

    fn is_destroyed(&self, form: &HostIdentity) -> bool {
        ScriptWorld::is_destroyed(self, &form.key)
    }
}
