//! The container screen's button hints, as the movie's constructor creates them: a label and a
//! PC key each, in creation order. Which of them show in the loot mode, and with which label, is
//! the movie's script logic; [`hint_states`] holds its reading in one place.

use crate::rendering::scaleform::hint_bar::{ButtonHint, HintKey};
use crate::sim::container_menu::Pane;
use crate::ui_layout::{LiteralKey, UiLayout, UiLayoutError, key_check_fields};

/// How many hints the constructor creates.
const HINT_COUNT: usize = 10;
/// How many labels the accept hint's getter chooses from.
const ACCEPT_LABEL_COUNT: usize = 6;
/// How many labels the take all hint's getter chooses from.
const TAKE_ALL_LABEL_COUNT: usize = 2;
/// How many labels `UpdateButtonHints` gives the equip hint.
const EQUIP_LABEL_COUNT: usize = 3;

/// What a hint does, named by the label the constructor creates it with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HintRole {
    SwitchToPlayer,
    SwitchToContainer,
    /// Takes or stores the selected stack.
    Accept,
    TakeAll,
    EquipOrStore,
    Sort,
    Inspect,
    Exit,
    /// The quantity menu's two hints.
    QuantityAccept,
    QuantityCancel,
}

impl HintRole {
    const ALL: [HintRole; HINT_COUNT] = [
        HintRole::SwitchToPlayer,
        HintRole::SwitchToContainer,
        HintRole::Accept,
        HintRole::TakeAll,
        HintRole::EquipOrStore,
        HintRole::Sort,
        HintRole::Inspect,
        HintRole::Exit,
        HintRole::QuantityAccept,
        HintRole::QuantityCancel,
    ];

    fn constructor_label(self) -> &'static str {
        match self {
            HintRole::SwitchToPlayer => "$TransferPlayerLabel",
            HintRole::SwitchToContainer => "$TransferContainerLabel",
            HintRole::Accept => "$STORE",
            HintRole::TakeAll => "$TAKE ALL",
            HintRole::EquipOrStore => "$EQUIP",
            HintRole::Sort => "$SORT",
            HintRole::Inspect => "$INSPECT",
            HintRole::Exit => "$EXIT",
            HintRole::QuantityAccept => "$ACCEPT",
            HintRole::QuantityCancel => "$CANCEL",
        }
    }
}

/// The accept hint's labels in the loot mode, among the ones its getter returns.
const TAKE_LABEL: &str = "$TAKE";
const STORE_LABEL: &str = "$STORE";
/// The take all hint's label in the loot mode, among the ones its getter returns.
const TAKE_ALL_LABEL: &str = "$TAKE ALL";
/// The equip hint's labels, among the ones `UpdateButtonHints` gives it.
const EQUIP_LABEL: &str = "$EQUIP";
const UNEQUIP_LABEL: &str = "$UNEQUIP";
const STORE_ALL_JUNK_LABEL: &str = "$StoreAllJunk";

pub struct HintKeys {
    labels: LiteralKey,
    pc_keys: LiteralKey,
    accept_labels: LiteralKey,
    take_all_labels: LiteralKey,
    equip_labels: LiteralKey,
}

key_check_fields!(HintKeys {
    labels,
    pc_keys,
    accept_labels,
    take_all_labels,
    equip_labels
});

impl HintKeys {
    pub const fn of(movie: &'static str) -> Self {
        Self {
            labels: LiteralKey::texts(
                movie,
                "ContainerMenu.<init>#new BSButtonHintData(0)",
                HINT_COUNT,
            ),
            pc_keys: LiteralKey::texts(
                movie,
                "ContainerMenu.<init>#new BSButtonHintData(1)",
                HINT_COUNT,
            ),
            accept_labels: LiteralKey::texts(
                movie,
                "ContainerMenu.get:AcceptButtonText#return",
                ACCEPT_LABEL_COUNT,
            ),
            take_all_labels: LiteralKey::texts(
                movie,
                "ContainerMenu.get:TakeAllText#return",
                TAKE_ALL_LABEL_COUNT,
            ),
            equip_labels: LiteralKey::texts(
                movie,
                "ContainerMenu.UpdateButtonHints#EquipOrStoreButton.ButtonText=",
                EQUIP_LABEL_COUNT,
            ),
        }
    }

    /// Checks that the literal list `key` of `count` labels holds each of `expected`, each with a
    /// translation.
    fn require_labels(
        layout: &UiLayout,
        key: &LiteralKey,
        count: usize,
        expected: &[&str],
    ) -> Result<(), UiLayoutError> {
        let labels: Vec<String> = (0..count)
            .map(|index| layout.lit_string(key, index))
            .collect::<Result<_, _>>()?;
        for label in expected {
            if !labels.iter().any(|known| known == label) {
                return Err(UiLayoutError::unresolved(
                    key.movie,
                    key.path,
                    format!("the hint has no label '{label}'"),
                ));
            }
            layout.translate_text(label)?;
        }
        Ok(())
    }

    pub fn resolve(&self, layout: &UiLayout) -> Result<HintLayout, UiLayoutError> {
        let labels = layout.literal_list(&self.labels)?;
        let mut hints = Vec::with_capacity(HINT_COUNT);
        for index in 0..labels.len() {
            let label = layout.lit_string(&self.labels, index)?;
            let role = HintRole::ALL
                .into_iter()
                .find(|role| role.constructor_label() == label)
                .ok_or_else(|| {
                    UiLayoutError::unresolved(
                        self.labels.movie,
                        self.labels.path,
                        format!("no hint role is created with the label '{label}'"),
                    )
                })?;
            layout.translate_text(&label)?;
            let pc_key = layout.lit_string(&self.pc_keys, index)?;
            let key = hint_key_of(&pc_key).ok_or_else(|| {
                UiLayoutError::unresolved(
                    self.pc_keys.movie,
                    self.pc_keys.path,
                    format!("'{pc_key}' is no key the hint bar names"),
                )
            })?;
            hints.push(MenuHint {
                role,
                label,
                key,
                pc_key,
            });
        }
        Self::require_labels(
            layout,
            &self.accept_labels,
            ACCEPT_LABEL_COUNT,
            &[TAKE_LABEL, STORE_LABEL],
        )?;
        Self::require_labels(
            layout,
            &self.take_all_labels,
            TAKE_ALL_LABEL_COUNT,
            &[TAKE_ALL_LABEL],
        )?;
        Self::require_labels(
            layout,
            &self.equip_labels,
            EQUIP_LABEL_COUNT,
            &[EQUIP_LABEL, UNEQUIP_LABEL, STORE_ALL_JUNK_LABEL],
        )?;
        Ok(HintLayout { hints })
    }
}

/// The hint bar's key for a PC key as the movie spells it, matched without regard to case.
pub fn hint_key_of(pc_key: &str) -> Option<HintKey> {
    HintKey::ALL
        .into_iter()
        .find(|key| key.label().eq_ignore_ascii_case(pc_key))
}

/// One hint as the constructor creates it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuHint {
    pub role: HintRole,
    label: String,
    key: HintKey,
    /// The PC key as the movie spells it.
    pub pc_key: String,
}

/// Every hint in creation order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HintLayout {
    hints: Vec<MenuHint>,
}

/// How a hint shows on the screen as it stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HintState {
    pub shown: bool,
    pub enabled: bool,
}

/// What the equip hint offers for the focused pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EquipHint {
    /// The player's selected stack can be equipped; `enabled` while it is equippable.
    Equip { enabled: bool },
    /// The player's selected stack is equipped.
    Unequip,
    /// On the container's pane: store every junk stack, `enabled` while the player holds one.
    StoreAllJunk { enabled: bool },
}

/// What the screen's state is to its hints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HintInputs {
    pub focus: Pane,
    pub player_has_stacks: bool,
    pub container_has_stacks: bool,
    pub equip: EquipHint,
    pub quantity_open: bool,
}

impl HintInputs {
    fn has_stacks(self, pane: Pane) -> bool {
        match pane {
            Pane::Player => self.player_has_stacks,
            Pane::Container => self.container_has_stacks,
        }
    }
}

/// Assumption, unmeasured, pending vanilla capture: the direct reading of the movie's hint
/// handling in its loot mode. While the quantity menu is open only its accept and cancel hints
/// show. Otherwise a switch hint shows while the other pane has the focus, enabled while its pane
/// lists stacks (the movie switches only to a list that shows items); the accept and sort hints
/// show, enabled while the focused pane lists stacks; take all shows, enabled while the
/// container holds stacks; the equip hint shows as [`EquipHint`] says (`ButtonVisible` is only
/// ever set true); inspect and exit show as created, and inspect does nothing.
pub fn hint_state(role: HintRole, inputs: HintInputs) -> HintState {
    let shown = |shown: bool, enabled: bool| HintState { shown, enabled };
    if inputs.quantity_open {
        let quantity = matches!(role, HintRole::QuantityAccept | HintRole::QuantityCancel);
        return shown(quantity, quantity);
    }
    match role {
        HintRole::SwitchToPlayer => shown(
            inputs.focus == Pane::Container,
            inputs.has_stacks(Pane::Player),
        ),
        HintRole::SwitchToContainer => shown(
            inputs.focus == Pane::Player,
            inputs.has_stacks(Pane::Container),
        ),
        HintRole::Accept | HintRole::Sort => shown(true, inputs.has_stacks(inputs.focus)),
        HintRole::TakeAll => shown(true, inputs.has_stacks(Pane::Container)),
        HintRole::EquipOrStore => shown(
            true,
            match inputs.equip {
                EquipHint::Equip { enabled } | EquipHint::StoreAllJunk { enabled } => enabled,
                EquipHint::Unequip => true,
            },
        ),
        HintRole::Inspect | HintRole::Exit => shown(true, true),
        HintRole::QuantityAccept | HintRole::QuantityCancel => shown(false, false),
    }
}

/// The accept hint's label: take from the container, store from the player (the direct reading
/// of the getter's labels in the loot mode).
fn accept_label(focus: Pane) -> &'static str {
    match focus {
        Pane::Container => TAKE_LABEL,
        Pane::Player => STORE_LABEL,
    }
}

fn equip_label(equip: EquipHint) -> &'static str {
    match equip {
        EquipHint::Equip { .. } => EQUIP_LABEL,
        EquipHint::Unequip => UNEQUIP_LABEL,
        EquipHint::StoreAllJunk { .. } => STORE_ALL_JUNK_LABEL,
    }
}

impl HintLayout {
    /// The hints the bar shows for `inputs`, in creation order.
    pub fn shown(&self, inputs: HintInputs) -> Vec<ButtonHint> {
        self.hints
            .iter()
            .filter_map(|hint| {
                let state = hint_state(hint.role, inputs);
                let label = match hint.role {
                    HintRole::Accept => accept_label(inputs.focus),
                    HintRole::TakeAll => TAKE_ALL_LABEL,
                    HintRole::EquipOrStore => equip_label(inputs.equip),
                    _ => hint.label.as_str(),
                };
                state.shown.then(|| {
                    ButtonHint::new(hint.key, label)
                        .spelled(hint.pc_key.clone())
                        .enabled(state.enabled)
                })
            })
            .collect()
    }

    /// Every hint as created.
    pub fn hints(&self) -> &[MenuHint] {
        &self.hints
    }
}

/// Hints created with `hints`' roles and PC keys, in that order.
#[cfg(test)]
pub(super) fn layout_of(hints: &[(HintRole, &str)]) -> HintLayout {
    HintLayout {
        hints: hints
            .iter()
            .map(|(role, pc_key)| MenuHint {
                role: *role,
                label: role.constructor_label().to_owned(),
                key: hint_key_of(pc_key).unwrap_or(HintKey::E),
                pc_key: (*pc_key).to_owned(),
            })
            .collect(),
    }
}

/// Every hint with the PC keys of an invented movie that spells them as the container menu does.
#[cfg(test)]
pub(super) fn test_layout() -> HintLayout {
    layout_of(&[
        (HintRole::SwitchToPlayer, "LT"),
        (HintRole::SwitchToContainer, "RT"),
        (HintRole::Accept, "Enter"),
        (HintRole::TakeAll, "R"),
        (HintRole::EquipOrStore, "T"),
        (HintRole::Sort, "Z"),
        (HintRole::Inspect, "X"),
        (HintRole::Exit, "TAB"),
        (HintRole::QuantityAccept, "E"),
        (HintRole::QuantityCancel, "TAB"),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs(focus: Pane, player: bool, container: bool) -> HintInputs {
        HintInputs {
            focus,
            player_has_stacks: player,
            container_has_stacks: container,
            equip: EquipHint::StoreAllJunk { enabled: false },
            quantity_open: false,
        }
    }

    fn layout() -> HintLayout {
        layout_of(&[
            (HintRole::SwitchToPlayer, "LT"),
            (HintRole::SwitchToContainer, "RT"),
            (HintRole::Accept, "Enter"),
            (HintRole::Exit, "TAB"),
            (HintRole::QuantityCancel, "TAB"),
        ])
    }

    fn labels(hints: &[ButtonHint]) -> Vec<(&str, bool)> {
        hints
            .iter()
            .map(|hint| (hint.label.as_str(), hint.enabled))
            .collect()
    }

    #[test]
    fn the_container_pane_offers_the_switch_to_the_player_and_take() {
        let hints = layout().shown(inputs(Pane::Container, true, true));

        assert_eq!(
            labels(&hints),
            [
                ("$TransferPlayerLabel", true),
                (TAKE_LABEL, true),
                ("$EXIT", true)
            ]
        );
    }

    #[test]
    fn the_player_pane_offers_the_switch_to_the_container_and_store() {
        let hints = layout().shown(inputs(Pane::Player, true, false));

        assert_eq!(
            labels(&hints),
            [
                ("$TransferContainerLabel", false),
                (STORE_LABEL, true),
                ("$EXIT", true)
            ]
        );
    }

    #[test]
    fn accept_is_greyed_out_while_the_focused_pane_is_empty() {
        let hints = layout().shown(inputs(Pane::Container, false, false));

        assert_eq!(labels(&hints)[1], (TAKE_LABEL, false));
    }

    #[test]
    fn the_keys_keep_the_movies_spelling() {
        let hints = layout().shown(inputs(Pane::Container, true, true));

        assert_eq!(hints[2].key, HintKey::Tab);
        assert_eq!(hints[2].key_text.as_deref(), Some("TAB"));
    }

    #[test]
    fn pc_keys_name_the_hint_bar_keys_whatever_their_case() {
        assert_eq!(hint_key_of("TAB"), Some(HintKey::Tab));
        assert_eq!(hint_key_of("Enter"), Some(HintKey::Enter));
        assert_eq!(hint_key_of("LT"), Some(HintKey::LeftTrigger));
        assert_eq!(hint_key_of("RT"), Some(HintKey::RightTrigger));
        assert_eq!(hint_key_of("Xenon_A"), None);
    }

    #[test]
    fn while_the_quantity_menu_is_open_only_its_hints_show() {
        let hints = test_layout().shown(HintInputs {
            quantity_open: true,
            ..inputs(Pane::Container, true, true)
        });

        assert_eq!(labels(&hints), [("$ACCEPT", true), ("$CANCEL", true)]);
    }

    #[test]
    fn the_equip_hint_names_what_its_key_does_on_each_pane() {
        let label_of = |equip| {
            test_layout()
                .shown(HintInputs {
                    equip,
                    ..inputs(Pane::Player, true, true)
                })
                .into_iter()
                .find(|hint| hint.key == HintKey::T)
                .map(|hint| (hint.label, hint.enabled))
        };

        assert_eq!(
            label_of(EquipHint::Equip { enabled: false }),
            Some((EQUIP_LABEL.to_owned(), false))
        );
        assert_eq!(
            label_of(EquipHint::Unequip),
            Some((UNEQUIP_LABEL.to_owned(), true))
        );
        assert_eq!(
            label_of(EquipHint::StoreAllJunk { enabled: true }),
            Some((STORE_ALL_JUNK_LABEL.to_owned(), true))
        );
    }

    #[test]
    fn take_all_and_sort_are_greyed_out_without_stacks_to_act_on() {
        let state = |role, player, container| {
            hint_state(role, inputs(Pane::Player, player, container)).enabled
        };

        assert!(!state(HintRole::TakeAll, true, false));
        assert!(state(HintRole::TakeAll, false, true));
        assert!(!state(HintRole::Sort, false, true));
        assert!(state(HintRole::Sort, true, false));
    }
}
