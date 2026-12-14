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

pub struct HintKeys {
    labels: LiteralKey,
    pc_keys: LiteralKey,
    accept_labels: LiteralKey,
}

key_check_fields!(HintKeys {
    labels,
    pc_keys,
    accept_labels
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
        }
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
        let accept_labels: Vec<String> = (0..ACCEPT_LABEL_COUNT)
            .map(|index| layout.lit_string(&self.accept_labels, index))
            .collect::<Result<_, _>>()?;
        for label in [TAKE_LABEL, STORE_LABEL] {
            if !accept_labels.iter().any(|known| known == label) {
                return Err(UiLayoutError::unresolved(
                    self.accept_labels.movie,
                    self.accept_labels.path,
                    format!("the accept hint has no label '{label}'"),
                ));
            }
            layout.translate_text(label)?;
        }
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

/// What the screen's state is to its hints: the focused pane and whether each pane lists stacks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HintInputs {
    pub focus: Pane,
    pub player_has_stacks: bool,
    pub container_has_stacks: bool,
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
/// handling in its loot mode. A switch hint shows while the other pane has the focus, enabled
/// while its pane lists stacks (the movie switches only to a list that shows items); the accept
/// hint always shows, enabled while the focused pane lists stacks; take all, equip, sort, inspect
/// and exit show as created; the quantity menu's hints show only while it is open, and it never
/// is in this version.
pub fn hint_state(role: HintRole, inputs: HintInputs) -> HintState {
    let shown = |shown: bool, enabled: bool| HintState { shown, enabled };
    match role {
        HintRole::SwitchToPlayer => shown(
            inputs.focus == Pane::Container,
            inputs.has_stacks(Pane::Player),
        ),
        HintRole::SwitchToContainer => shown(
            inputs.focus == Pane::Player,
            inputs.has_stacks(Pane::Container),
        ),
        HintRole::Accept => shown(true, inputs.has_stacks(inputs.focus)),
        HintRole::TakeAll
        | HintRole::EquipOrStore
        | HintRole::Sort
        | HintRole::Inspect
        | HintRole::Exit => shown(true, true),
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

impl HintLayout {
    /// The hints the bar shows for `inputs`, in creation order.
    pub fn shown(&self, inputs: HintInputs) -> Vec<ButtonHint> {
        self.hints
            .iter()
            .filter_map(|hint| {
                let state = hint_state(hint.role, inputs);
                let label = match hint.role {
                    HintRole::Accept => accept_label(inputs.focus),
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
}
