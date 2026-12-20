//! What the scripts may ask about the world, and the per-reference state scripts change: enable
//! state, blocked activation, destruction.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::{LOG_TARGET, PLAYER_REF, identity, player_form};
use crate::conditions::PLAYER_BASE;
use crate::papyrus::{HostForm, HostIdentity, HostView, SitState};
use crate::rendering::world_streamer::{
    BaseForm, CellScripts, EnableIndex, EnableOverlay, ScriptPlacement, native_type_of,
};
use crate::sim::{EntityId, FurniturePhase, PlayerFurniture, refr_entity_id};

/// A placed reference the scripts know of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RefState {
    pub native_type: &'static str,
    pub initially_enabled: bool,
    /// The player activates it in the original (see `ScriptPlacement::activated`).
    pub activated: bool,
    /// Its base form, when the data names one.
    pub base: Option<BaseForm>,
    /// Its cell is drawn.
    pub loaded: bool,
    /// The engine built its 3D when its cell was drawn this time (it was enabled then, or a
    /// script disabled it too late for the load) and nobody took it since: only such a reference
    /// can be drawn again without the cell loading again.
    pub placed: bool,
    /// Its 3D is in the world: it is placed and enabled. `OnLoad` and `OnUnload` follow this,
    /// not the cell or the enable state alone.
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
    /// The cell whose script data holds the linked references of each reference that has any.
    linked: HashMap<String, Arc<CellScripts>>,
    enable_index: EnableIndex,
    /// The enable state scripts set this session, by reference; the cell loads read it too.
    overlay: EnableOverlay,
    /// Enable changes made before the enable-parent index was read, whose children follow once
    /// it is: the last change of each reference, with its place in the order of all changes.
    unpropagated: Vec<(String, bool, u64)>,
    /// The place of the last change scripts made to each reference before the index was read,
    /// so a replayed parent change never overrides a later change of a child.
    changed_at: HashMap<String, u64>,
    /// Counts the enable changes made before the index was read.
    changes_made: u64,
    /// Blocked references, with whether the activation text is hidden.
    blocked: HashMap<String, bool>,
    destroyed: HashSet<String>,
    /// The furniture the player is in, as the sim last reported it.
    player_furniture: Option<PlayerFurniture>,
    /// The actors whose sit state was asked for although only the player's is modelled, so each
    /// is logged once without building a key per call.
    sit_state_asked: RefCell<HashSet<String>>,
}

impl ScriptWorld {
    pub(crate) fn new(overlay: EnableOverlay, enable_index: EnableIndex) -> Self {
        Self {
            refs: HashMap::new(),
            keys: HashMap::new(),
            linked: HashMap::new(),
            enable_index,
            overlay,
            unpropagated: Vec::new(),
            changed_at: HashMap::new(),
            changes_made: 0,
            blocked: HashMap::new(),
            destroyed: HashSet::new(),
            player_furniture: None,
            sit_state_asked: RefCell::default(),
        }
    }

    pub(crate) fn set_player_furniture(&mut self, furniture: Option<PlayerFurniture>) {
        self.player_furniture = furniture;
    }

    /// Whether this is the first time the sit state of the actor `key` is asked for.
    pub(super) fn first_sit_state_ask(&self, key: &str) -> bool {
        let mut asked = self.sit_state_asked.borrow_mut();
        !asked.contains(key) && asked.insert(key.to_owned())
    }

    fn warn_sit_state_not_modelled(&self, key: &str) {
        if self.first_sit_state_ask(key) {
            tracing::warn!("actor furniture state not modelled: {key} answers not sitting");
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
            enable_changes: self.overlay.len(),
        }
    }

    /// Learns the references of a drawn cell. Returns those a script disabled that the cell was
    /// loaded with anyway.
    pub(crate) fn cell_loaded(&mut self, cell: &Arc<CellScripts>) -> Vec<String> {
        for key in cell.linked.keys() {
            self.linked.insert(key.clone(), Arc::clone(cell));
        }
        let overlay = self.overlay.snapshot();
        let mut stale = Vec::new();
        for placement in &cell.placements {
            let built = cell.built(placement);
            // A script disabled it after the load read the enable state: it is hidden at once.
            if built && overlay.get(&placement.key) == Some(&false) {
                stale.push(placement.key.clone());
            }
            if let Some(state) = self.refs.get_mut(&placement.key) {
                state.loaded = true;
                state.placed = built;
                continue;
            }
            self.keys
                .insert(refr_entity_id(&placement.key), placement.key.clone());
            self.refs.insert(
                placement.key.clone(),
                RefState {
                    native_type: placement.native_type,
                    initially_enabled: placement.initially_enabled,
                    activated: placement.activated,
                    base: placement.base.clone(),
                    loaded: true,
                    placed: built,
                    drawn: false,
                    cell_attached: false,
                    attached: false,
                },
            );
        }
        stale
    }

    /// Learns the links of the persistent references, so `GetLinkedRef` answers for them
    /// without their cell; a link a drawn cell gave stays.
    pub(crate) fn know_persistent_links(&mut self, persistent: &Arc<CellScripts>) {
        for key in persistent.linked.keys() {
            self.linked
                .entry(key.clone())
                .or_insert_with(|| Arc::clone(persistent));
        }
    }

    /// Learns the persistent references among `placements` that carry scripts, none of them
    /// drawn. Marks them attached and returns those not attached before, in placement order: the
    /// references whose attach the caller queues.
    pub(crate) fn know_persistent_placements(
        &mut self,
        persistent: &CellScripts,
        placements: &[ScriptPlacement],
    ) -> Vec<String> {
        let mut unattached = Vec::new();
        for placement in placements {
            if !persistent.scripts.contains_key(&placement.key) {
                continue;
            }
            let state = self.refs.entry(placement.key.clone()).or_insert_with(|| {
                self.keys
                    .insert(refr_entity_id(&placement.key), placement.key.clone());
                RefState {
                    native_type: placement.native_type,
                    initially_enabled: placement.initially_enabled,
                    activated: placement.activated,
                    base: placement.base.clone(),
                    loaded: false,
                    placed: false,
                    drawn: false,
                    cell_attached: false,
                    attached: false,
                }
            });
            if !state.attached {
                state.attached = true;
                unattached.push(placement.key.clone());
            }
        }
        unattached
    }

    /// The enable state scripts set, as a cell load reads it.
    #[cfg(test)]
    pub(crate) fn enable_snapshot(&self) -> Arc<HashMap<String, bool>> {
        self.overlay.snapshot()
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
                    state.placed = false;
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
        self.overlay.get(key).unwrap_or_else(|| {
            self.refs
                .get(key)
                .is_none_or(|state| state.initially_enabled)
        })
    }

    pub(crate) fn is_destroyed(&self, key: &str) -> bool {
        self.destroyed.contains(key)
    }

    /// Destroyed or disabled: never a target, activation does nothing, no trigger volume.
    pub(crate) fn is_inert(&self, key: &str) -> bool {
        self.is_destroyed(key) || !self.is_enabled(key)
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
    /// equals the data. Before the enable-parent index is read only `key` changes, and its
    /// children follow in [`Self::propagate_waiting`] with the outcome they would have had with
    /// the index read. Returns the references whose state changed, in order.
    pub(crate) fn set_enabled(&mut self, key: &str, enabled: bool) -> Vec<(String, bool)> {
        if self.enable_index.get().is_none() {
            crate::utils::info_once("papyrus-enable-index-pending", || {
                "the enable-parent index is still being read; enable children follow once it is"
                    .to_owned()
            });
            self.changes_made += 1;
            self.changed_at.insert(key.to_owned(), self.changes_made);
            self.unpropagated.retain(|(waiting, ..)| waiting != key);
            self.unpropagated
                .push((key.to_owned(), enabled, self.changes_made));
        }
        self.apply_enabled(key, enabled, None)
    }

    /// Carries the enable changes made before the enable-parent index was read on to the
    /// children, once it is. Returns the references whose state changed, in order.
    pub(crate) fn propagate_waiting(&mut self) -> Vec<(String, bool)> {
        if self.unpropagated.is_empty() || self.enable_index.get().is_none() {
            return Vec::new();
        }
        tracing::info!(
            target: LOG_TARGET,
            "the enable-parent index is read; {} earlier enable changes reach their children now",
            self.unpropagated.len()
        );
        let mut changes = Vec::new();
        for (key, enabled, made_at) in std::mem::take(&mut self.unpropagated) {
            changes.extend(self.apply_enabled(&key, enabled, Some(made_at)));
        }
        self.changed_at.clear();
        changes
    }

    /// Sets the state from `key` down its children. `replayed_from` is the place of a change
    /// made before the index was read, carried on now: `key` itself keeps the state it has, and a
    /// child a script changed later keeps its own, with its children.
    fn apply_enabled(
        &mut self,
        key: &str,
        enabled: bool,
        replayed_from: Option<u64>,
    ) -> Vec<(String, bool)> {
        let mut changes = Vec::new();
        let mut recorded = Vec::new();
        let mut visited = HashSet::new();
        let mut pending = vec![(key.to_owned(), enabled)];
        while let Some((current, enabled)) = pending.pop() {
            if !visited.insert(current.clone()) {
                continue;
            }
            let changed_later = replayed_from.is_some_and(|made_at| {
                current != key
                    && self
                        .changed_at
                        .get(&current)
                        .is_some_and(|child_at| *child_at > made_at)
            });
            if changed_later {
                continue;
            }
            if let Some(index) = self.enable_index.get() {
                for child in index.of(&current).iter().rev() {
                    pending.push((child.child.clone(), enabled != child.opposite));
                }
            }
            if current == key && replayed_from.is_some() {
                continue;
            }
            if ScriptWorld::is_enabled(self, &current) != enabled {
                changes.push((current.clone(), enabled));
            }
            recorded.push((current, enabled));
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

/// What `Actor.GetSitState` answers for the player's furniture phase (`None`: in no furniture).
///
/// 2 for the whole `Seated` phase, 4 while it stands up, 0 otherwise, the entering phase
/// included. In single-animation furniture `Seated` is the furniture's clip and the clip's end
/// releases the player, so there the phase and "the clip plays" are the same. Furniture with
/// several states (a seated idle loop, the cryo pod, terminals) is not handled yet: what the
/// original answers once such a clip has ended and the player stays in the furniture is not
/// measured, and this mapping would still answer 2. Evidence:
/// - MEASURED in the original, in saves the user played: the console's `getsitting` read 2
///   during the vault panel's furniture clip (runs `pf_cr2_panel`, from `vault_panel_s6`) and 0
///   in the Pip-Boy pickup runs (`pf_cr2_pickup`, from `vault_auto_1109`) while the player moved
///   onto the marker, at 1.34 s already on it. The Papyrus page for `GetSitState` documents 2 as "in the process of sitting
///   down (playing the animation)" and 0 as not sitting, so the console reading is taken as the
///   function's answer.
/// - ASSUMED: 4 while the player stands up, from the public Creation Kit wiki (a summary of it:
///   4 is sitting and wants to stand) and a forum post that reads 4 from the exit key press
///   through the exit animation. Neither was measured.
///
/// The vault door control panel's script requires `GetSitState() == 0`: 0 lets it go on, any
/// other value stops it. Only 0 against not-0 matters on that route, so a wrong guess for 2 or
/// 4 changes nothing there.
fn sit_state_of(phase: Option<FurniturePhase>) -> SitState {
    match phase {
        None | Some(FurniturePhase::Entering) => SitState::NotSitting,
        Some(FurniturePhase::Seated) => SitState::SittingDown,
        Some(FurniturePhase::Leaving) => SitState::WantsToStand,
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

    /// Only the player's furniture state is modelled; every other actor answers `NotSitting`,
    /// logged once per actor.
    fn sit_state(&self, form: &HostIdentity) -> SitState {
        if form.key != PLAYER_REF {
            self.warn_sit_state_not_modelled(&form.key);
            return SitState::NotSitting;
        }
        sit_state_of(
            self.player_furniture
                .as_ref()
                .map(|furniture| furniture.phase),
        )
    }

    fn is_furniture_in_use(&self, form: &HostIdentity) -> bool {
        self.player_furniture
            .as_ref()
            .is_some_and(|furniture| furniture.reference == form.key)
    }

    /// The player's base is its fixed player record; a placed reference's is the one its data names.
    fn base_object(&self, form: &HostIdentity) -> Option<HostForm> {
        let (key, native_type) = if form.key == PLAYER_REF {
            (PLAYER_BASE, "ActorBase")
        } else {
            let base = self.refs.get(&form.key)?.base.as_ref()?;
            (base.key.as_str(), base.native_type)
        };
        Some(HostForm {
            identity: identity(key),
            native_type: native_type.to_owned(),
        })
    }
}
