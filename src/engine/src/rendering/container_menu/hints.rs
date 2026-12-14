//! The container screen's button hints, as the movie's constructor creates them, a label and a PC
//! key each, in the order `PopulateButtonBar` hands them to the bar. Which of them show in the
//! loot mode, and with which label, is the movie's script logic; [`hint_shown`] holds its reading
//! in one place.
//!
//! The two pane-switch hints are not the screen's: their PC keys name the controller's triggers,
//! which no keyboard key stands for, so the keyboard shows and binds neither (measured in the
//! original, job 20261214-0953-cl_xfer_keys: no pane-switch hint in either pane's focus). The
//! panes take the focus from the pointer and when the focused list empties.

use super::input::is_controller_only;
use crate::rendering::scaleform::hint_bar::{ButtonHint, HintKey};
use crate::sim::container_menu::Pane;
use crate::ui_layout::{LiteralKey, ReferenceListKey, UiLayout, UiLayoutError, key_check_fields};

/// How many hints the constructor creates.
const HINT_COUNT: usize = 10;
/// The labels the constructor creates the pane-switch hints with.
const PANE_SWITCH_LABELS: [&str; 2] = ["$TransferPlayerLabel", "$TransferContainerLabel"];
/// How many labels the accept hint's getter chooses from.
const ACCEPT_LABEL_COUNT: usize = 6;
/// How many labels the take all hint's getter chooses from.
const TAKE_ALL_LABEL_COUNT: usize = 2;
/// How many labels `UpdateButtonHints` gives the equip hint.
const EQUIP_LABEL_COUNT: usize = 3;
/// The member the constructor keeps each hint in, which `PopulateButtonBar` hands to the bar, by
/// the label the constructor creates the hint with. The document names the members the bar
/// receives but does not link a member to its `new BSButtonHintData` call; it links one, the equip
/// hint's member, whose labels `UpdateButtonHints` sets (`#EquipOrStoreButton.ButtonText=`), to
/// the constructor's `$EQUIP`. Assumption, unmeasured: the others are paired by their names. The
/// order they give the hints the keyboard shows agrees with the original's hint row (measured in
/// the original, job 20261214-0953-cl_xfer_keys: take or store, take all, inspect, exit, sort, in
/// both panes' focus).
const MEMBERS: [(&str, Member); HINT_COUNT] = [
    (
        "SwitchToPlayerButton",
        Member::PaneSwitch(PANE_SWITCH_LABELS[0]),
    ),
    (
        "SwitchToContainerButton",
        Member::PaneSwitch(PANE_SWITCH_LABELS[1]),
    ),
    ("AcceptButton", Member::Hint(HintRole::Accept)),
    ("TakeAllButton", Member::Hint(HintRole::TakeAll)),
    ("EquipOrStoreButton", Member::Hint(HintRole::EquipOrStore)),
    ("SortButton", Member::Hint(HintRole::Sort)),
    ("InspectButton", Member::Hint(HintRole::Inspect)),
    ("ExitButton", Member::Hint(HintRole::Exit)),
    (
        "QuantityAcceptButton",
        Member::Hint(HintRole::QuantityAccept),
    ),
    (
        "QuantityCancelButton",
        Member::Hint(HintRole::QuantityCancel),
    ),
];

/// What a hint member holds: a pane-switch hint, created with its label, or one of the screen's.
#[derive(Clone, Copy, Debug)]
enum Member {
    PaneSwitch(&'static str),
    Hint(HintRole),
}

impl Member {
    fn label(self) -> &'static str {
        match self {
            Member::PaneSwitch(label) => label,
            Member::Hint(role) => role.constructor_label(),
        }
    }
}

/// What a hint does, named by the label the constructor creates it with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HintRole {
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
    fn constructor_label(self) -> &'static str {
        match self {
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
    /// The members `PopulateButtonBar` hands to the bar, in order.
    bar_order: ReferenceListKey,
    accept_labels: LiteralKey,
    take_all_labels: LiteralKey,
    equip_labels: LiteralKey,
}

key_check_fields!(HintKeys {
    labels,
    pc_keys,
    bar_order,
    accept_labels,
    take_all_labels,
    equip_labels
});

/// The members `PopulateButtonBar` hands the bar, in the order it hands them over.
pub(super) const HINT_ORDER: &str = "ContainerMenu.PopulateButtonBar#$1.push(0)";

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
            bar_order: ReferenceListKey::new(movie, HINT_ORDER, HINT_COUNT),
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

    /// Each hint member the bar receives, in order, with the constructor's index of its hint.
    fn bar_order(
        &self,
        layout: &UiLayout,
        labels: &[String],
    ) -> Result<Vec<(Member, usize)>, UiLayoutError> {
        let unresolved = |key: &ReferenceListKey, reason: String| {
            UiLayoutError::unresolved(key.movie, key.path, reason)
        };
        let mut order: Vec<(Member, usize)> = Vec::with_capacity(HINT_COUNT);
        for name in layout.reference_list(&self.bar_order)? {
            let member = MEMBERS
                .iter()
                .find_map(|(known, member)| (*known == name).then_some(*member))
                .ok_or_else(|| {
                    unresolved(
                        &self.bar_order,
                        format!("the bar receives '{name}', no hint"),
                    )
                })?;
            let label = member.label();
            let index = labels
                .iter()
                .position(|created| created == label)
                .ok_or_else(|| {
                    UiLayoutError::unresolved(
                        self.labels.movie,
                        self.labels.path,
                        format!("no hint is created with the label '{label}' of '{name}'"),
                    )
                })?;
            if order.iter().any(|(_, seen)| *seen == index) {
                return Err(unresolved(
                    &self.bar_order,
                    format!("the bar receives '{name}' twice"),
                ));
            }
            order.push((member, index));
        }
        Ok(order)
    }

    pub fn resolve(&self, layout: &UiLayout) -> Result<HintLayout, UiLayoutError> {
        let labels = (0..HINT_COUNT)
            .map(|index| layout.lit_string(&self.labels, index))
            .collect::<Result<Vec<_>, _>>()?;
        let mut hints = Vec::with_capacity(HINT_COUNT);
        for (member, index) in self.bar_order(layout, &labels)? {
            let pc_key = layout.lit_string(&self.pc_keys, index)?;
            let role = match member {
                Member::Hint(role) => role,
                Member::PaneSwitch(_) if is_controller_only(&pc_key) => continue,
                Member::PaneSwitch(label) => {
                    return Err(UiLayoutError::unresolved(
                        self.pc_keys.movie,
                        self.pc_keys.path,
                        format!("the pane-switch hint '{label}' has the keyboard key '{pc_key}'"),
                    ));
                }
            };
            let label = labels[index].clone();
            layout.translate_text(&label)?;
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

/// Every hint the keyboard shows, in the order the bar receives them.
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

/// Whether a hint shows in the movie's loot mode.
///
/// No hint is greyed out. Measured in the original, job 20261214-0953-cl_xfer_keys, in two
/// states: nothing dimmed with the container's pane focused, nor with the player's focused and
/// the container empty, the take all hint included. The document holds no constant for any
/// hint's `ButtonDisabled`, which settles nothing: it records constants only, not values the
/// script computes.
///
/// The equip hint: read from the document, `UpdateButtonHints` sets its `ButtonVisible`
/// (`ContainerMenu.UpdateButtonHints#EquipOrStoreButton.ButtonVisible=`) and its label from three
/// (`#EquipOrStoreButton.ButtonText=`). Assumption, unmeasured: the engine shows the hint while
/// its action applies. Supporting information, not a measurement of the condition: the
/// document's list of the members `PopulateButtonBar` hands over
/// (`ContainerMenu.PopulateButtonBar#$1.push(0)`) does not record which of them are handed over
/// conditionally, and the original showed no T hint in either state of job
/// 20261214-0953-cl_xfer_keys (ammo selected on the player's pane, mixed stacks on the
/// container's).
///
/// Assumption, unmeasured: while the quantity menu is open only its accept and cancel hints
/// show; every other hint shows as created.
pub fn hint_shown(role: HintRole, inputs: HintInputs) -> bool {
    if inputs.quantity_open {
        return matches!(role, HintRole::QuantityAccept | HintRole::QuantityCancel);
    }
    match role {
        HintRole::EquipOrStore => inputs.equip.applies(),
        HintRole::QuantityAccept | HintRole::QuantityCancel => false,
        HintRole::Accept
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
    /// The hints the bar shows for `inputs`, in the order it receives them: those
    /// [`hint_shown`] shows.
    pub fn shown(&self, inputs: HintInputs) -> Vec<ButtonHint> {
        self.hints
            .iter()
            .filter(|hint| hint_shown(hint.role, inputs))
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

    /// Every hint the keyboard shows.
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

/// Every keyboard hint, in the container menu's bar order, with the PC keys of an invented movie
/// that spells them as the container menu does.
#[cfg(test)]
pub(super) fn test_layout() -> HintLayout {
    layout_of(&[
        (HintRole::Accept, "Enter"),
        (HintRole::TakeAll, "R"),
        (HintRole::EquipOrStore, "T"),
        (HintRole::Inspect, "X"),
        (HintRole::Exit, "TAB"),
        (HintRole::QuantityAccept, "E"),
        (HintRole::QuantityCancel, "TAB"),
        (HintRole::Sort, "Z"),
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
                ("$INSPECT", true),
                ("$EXIT", true),
                ("$SORT", true)
            ]
        );
    }

    #[test]
    fn the_player_pane_shows_store_where_the_container_pane_shows_take() {
        let hints = test_layout().shown(inputs(Pane::Player, EquipHint::Equip { applies: false }));

        assert_eq!(labels(&hints)[0], (STORE_LABEL, true));
        assert_eq!(hints.len(), 5);
    }

    const MOVIE: &str = "Fixture";
    static KEYS: HintKeys = HintKeys::of(MOVIE);

    /// The members in an invented order the bar receives them in, unlike the creation order.
    const BAR_ORDER: [&str; HINT_COUNT] = [
        "ExitButton",
        "SwitchToPlayerButton",
        "SortButton",
        "AcceptButton",
        "SwitchToContainerButton",
        "QuantityCancelButton",
        "TakeAllButton",
        "InspectButton",
        "EquipOrStoreButton",
        "QuantityAcceptButton",
    ];

    /// The fixture's hints, created with the pane-switch hints on `switch_keys` and handed to the
    /// bar in `bar_order`, and every label the getters choose from, each translated to itself.
    fn fixture(switch_keys: [&str; 2], bar_order: &[&str]) -> UiLayout {
        let created = [
            (PANE_SWITCH_LABELS[0], switch_keys[0]),
            (PANE_SWITCH_LABELS[1], switch_keys[1]),
            ("$STORE", "Enter"),
            ("$TAKE ALL", "R"),
            ("$EQUIP", "T"),
            ("$SORT", "Z"),
            ("$INSPECT", "X"),
            ("$EXIT", "TAB"),
            ("$ACCEPT", "E"),
            ("$CANCEL", "TAB"),
        ];
        let texts = |values: Vec<&str>| serde_json::json!({ "values": values });
        let overlay = serde_json::json!({
            "literals": {
                (KEYS.labels.path): texts(created.iter().map(|(label, _)| *label).collect()),
                (KEYS.pc_keys.path): texts(created.iter().map(|(_, key)| *key).collect()),
                (KEYS.accept_labels.path):
                    texts(vec!["$TestA", "$TestB", "$TestC", TAKE_LABEL, "$TestD", STORE_LABEL]),
                (KEYS.take_all_labels.path): texts(vec![TAKE_ALL_LABEL, "$TestE"]),
                (KEYS.equip_labels.path):
                    texts(vec![UNEQUIP_LABEL, EQUIP_LABEL, STORE_ALL_JUNK_LABEL]),
            },
            "referenceLists": { (KEYS.bar_order.path): bar_order },
        });
        let mut documents =
            crate::ui_layout::test_support::synthesized_documents(&[&KEYS], &[(MOVIE, overlay)]);
        for (label, _) in created {
            documents.translate["entries"][label] = serde_json::json!(label);
        }
        for label in [TAKE_LABEL, UNEQUIP_LABEL, STORE_ALL_JUNK_LABEL] {
            documents.translate["entries"][label] = serde_json::json!(label);
        }
        documents.layout()
    }

    fn roles(hints: &HintLayout) -> Vec<HintRole> {
        hints.hints().iter().map(|hint| hint.role).collect()
    }

    #[test]
    fn the_hints_follow_the_order_the_bar_receives_them_in_without_the_pane_switch_hints() {
        let hints = KEYS.resolve(&fixture(["LT", "RT"], &BAR_ORDER)).unwrap();

        assert_eq!(
            roles(&hints),
            [
                HintRole::Exit,
                HintRole::Sort,
                HintRole::Accept,
                HintRole::QuantityCancel,
                HintRole::TakeAll,
                HintRole::Inspect,
                HintRole::EquipOrStore,
                HintRole::QuantityAccept,
            ]
        );
        assert_eq!(hints.hints()[1].pc_key, "Z", "each hint keeps its own key");
    }

    #[test]
    fn a_pane_switch_hint_on_a_keyboard_key_is_refused() {
        let error = KEYS.resolve(&fixture(["LT", "C"], &BAR_ORDER)).unwrap_err();

        assert!(error.to_string().contains("'C'"), "{error}");
    }

    #[test]
    fn a_bar_order_naming_an_unknown_or_a_repeated_member_is_refused() {
        let mut unknown = BAR_ORDER;
        unknown[3] = "TestButton";
        let mut repeated = BAR_ORDER;
        repeated[3] = BAR_ORDER[0];

        for (order, naming) in [(unknown, "TestButton"), (repeated, "twice")] {
            let error = KEYS.resolve(&fixture(["LT", "RT"], &order)).unwrap_err();
            assert!(error.to_string().contains(naming), "{naming} in {error}");
        }
    }

    /// The installed movie hands its hints to the bar in the order of `PopulateButtonBar`'s
    /// members, which puts the sort hint last.
    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the installer's layout documents"]
    fn the_installed_bar_receives_the_hints_in_the_order_populate_button_bar_pushes_them() {
        let layout = crate::ui_layout::test_support::installed_layout();
        let keys = HintKeys::of(super::super::layout::MOVIE);

        assert_eq!(
            layout.reference_list(&keys.bar_order).unwrap(),
            [
                "SwitchToPlayerButton",
                "SwitchToContainerButton",
                "AcceptButton",
                "TakeAllButton",
                "EquipOrStoreButton",
                "InspectButton",
                "ExitButton",
                "QuantityAcceptButton",
                "QuantityCancelButton",
                "SortButton",
            ]
        );
        assert_eq!(
            roles(&keys.resolve(&layout).unwrap()),
            [
                HintRole::Accept,
                HintRole::TakeAll,
                HintRole::EquipOrStore,
                HintRole::Inspect,
                HintRole::Exit,
                HintRole::QuantityAccept,
                HintRole::QuantityCancel,
                HintRole::Sort,
            ]
        );
    }

    #[test]
    fn the_keys_keep_the_movies_spelling() {
        let hints = test_layout().shown(inputs(Pane::Container, NO_JUNK));

        assert_eq!(hints[3].key, HintKey::Tab);
        assert_eq!(hints[3].key_text.as_deref(), Some("TAB"));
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
