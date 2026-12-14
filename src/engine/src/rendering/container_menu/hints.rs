//! The container screen's button hints, as the movie's constructor creates them: a label and a
//! PC key each, in creation order. Which of them show in the loot mode, and with which label, is
//! the movie's script logic; [`hint_shown`] holds its reading in one place.

use super::input::is_controller_only;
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

/// What the equip hint offers for the focused pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EquipHint {
    /// The player's selected stack can be equipped; `applies` while it is equippable.
    Equip { applies: bool },
    /// The player's selected stack is equipped.
    Unequip,
    /// On the container's pane: store every junk stack, `applies` while the player holds one.
    StoreAllJunk { applies: bool },
}

impl EquipHint {
    fn applies(self) -> bool {
        match self {
            EquipHint::Equip { applies } | EquipHint::StoreAllJunk { applies } => applies,
            EquipHint::Unequip => true,
        }
    }
}

/// What the screen's state is to its hints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HintInputs {
    pub focus: Pane,
    pub equip: EquipHint,
    pub quantity_open: bool,
}

/// Whether a hint shows, the reading of the movie's hint handling in its loot mode. No hint is
/// ever greyed out: the movie assigns no constant to any hint's `ButtonDisabled`, whose data
/// starts `false` (measured in the original, job 20261214-0953-cl_xfer_keys: nothing dimmed in
/// either pane's focus, take all neither with the container empty). While the quantity menu is
/// open only its accept and cancel hints show. Otherwise the equip hint shows only while its
/// action applies: `UpdateButtonHints` sets its `ButtonVisible`, not its `ButtonDisabled`
/// (measured: no T hint with ammo selected on the player's pane nor on the container's pane);
/// every other hint shows as created, the switch hints only where their key is a keyboard key
/// (see [`HintLayout::shown`]). Assumption, unmeasured: the equip hint with an equippable or
/// equipped stack selected and with junk carried.
pub fn hint_shown(role: HintRole, inputs: HintInputs) -> bool {
    if inputs.quantity_open {
        return matches!(role, HintRole::QuantityAccept | HintRole::QuantityCancel);
    }
    match role {
        HintRole::EquipOrStore => inputs.equip.applies(),
        HintRole::QuantityAccept | HintRole::QuantityCancel => false,
        HintRole::SwitchToPlayer
        | HintRole::SwitchToContainer
        | HintRole::Accept
        | HintRole::TakeAll
        | HintRole::Sort
        | HintRole::Inspect
        | HintRole::Exit => true,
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
    /// The hints the bar shows for `inputs`, in creation order: those [`hint_shown`] shows whose
    /// PC key is a keyboard key, as the keyboard is the only input the screen takes keys from.
    /// Not read from the document: the original shows the sort hint last, after exit, where the
    /// constructor creates it before inspect; the order the hints reach the bar is not in the
    /// document's constants.
    pub fn shown(&self, inputs: HintInputs) -> Vec<ButtonHint> {
        self.hints
            .iter()
            .filter(|hint| !is_controller_only(&hint.pc_key) && hint_shown(hint.role, inputs))
            .map(|hint| {
                let label = match hint.role {
                    HintRole::Accept => accept_label(inputs.focus),
                    HintRole::TakeAll => TAKE_ALL_LABEL,
                    HintRole::EquipOrStore => equip_label(inputs.equip),
                    _ => hint.label.as_str(),
                };
                ButtonHint::new(hint.key, label).spelled(hint.pc_key.clone())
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

    fn inputs(focus: Pane, equip: EquipHint) -> HintInputs {
        HintInputs {
            focus,
            equip,
            quantity_open: false,
        }
    }

    const NO_JUNK: EquipHint = EquipHint::StoreAllJunk { applies: false };

    fn labels(hints: &[ButtonHint]) -> Vec<(&str, bool)> {
        hints
            .iter()
            .map(|hint| (hint.label.as_str(), hint.enabled))
            .collect()
    }

    #[test]
    fn the_container_pane_shows_take_and_the_keyboard_hints_none_greyed_out() {
        let hints = test_layout().shown(inputs(Pane::Container, NO_JUNK));

        assert_eq!(
            labels(&hints),
            [
                (TAKE_LABEL, true),
                (TAKE_ALL_LABEL, true),
                ("$SORT", true),
                ("$INSPECT", true),
                ("$EXIT", true)
            ]
        );
    }

    #[test]
    fn the_player_pane_shows_store_where_the_container_pane_shows_take() {
        let hints = test_layout().shown(inputs(Pane::Player, EquipHint::Equip { applies: false }));

        assert_eq!(labels(&hints)[0], (STORE_LABEL, true));
        assert_eq!(hints.len(), 5);
    }

    #[test]
    fn the_trigger_hints_show_on_no_pane() {
        for focus in [Pane::Player, Pane::Container] {
            let hints = test_layout().shown(inputs(focus, NO_JUNK));

            assert!(
                hints
                    .iter()
                    .all(|hint| hint.key != HintKey::LeftTrigger
                        && hint.key != HintKey::RightTrigger),
                "{focus:?}"
            );
        }
    }

    #[test]
    fn the_keys_keep_the_movies_spelling() {
        let hints = test_layout().shown(inputs(Pane::Container, NO_JUNK));

        assert_eq!(hints[4].key, HintKey::Tab);
        assert_eq!(hints[4].key_text.as_deref(), Some("TAB"));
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
            ..inputs(Pane::Container, NO_JUNK)
        });

        assert_eq!(labels(&hints), [("$ACCEPT", true), ("$CANCEL", true)]);
    }

    #[test]
    fn the_equip_hint_shows_only_while_its_action_applies_and_names_it() {
        let label_of = |focus, equip| {
            test_layout()
                .shown(inputs(focus, equip))
                .into_iter()
                .find(|hint| hint.key == HintKey::T)
                .map(|hint| hint.label)
        };

        assert_eq!(
            label_of(Pane::Player, EquipHint::Equip { applies: false }),
            None
        );
        assert_eq!(
            label_of(Pane::Player, EquipHint::Equip { applies: true }),
            Some(EQUIP_LABEL.to_owned())
        );
        assert_eq!(
            label_of(Pane::Player, EquipHint::Unequip),
            Some(UNEQUIP_LABEL.to_owned())
        );
        assert_eq!(label_of(Pane::Container, NO_JUNK), None);
        assert_eq!(
            label_of(Pane::Container, EquipHint::StoreAllJunk { applies: true }),
            Some(STORE_ALL_JUNK_LABEL.to_owned())
        );
    }
}
