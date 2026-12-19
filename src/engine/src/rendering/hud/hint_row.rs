//! A row of button hints in the HUD movie, drawn as text items: each hint is its key caption and
//! its label, laid out, spaced, centred on its bar and greyed out when disabled by the rules of the
//! shared button hint component ([`ButtonHintRules`]). The rollover and the quick-loot list each
//! place one bar.

use super::field_text::{ScreenMap, TextExtent, TextItem};
use super::layout::Layout;
use super::text_face::TextFace;
use crate::rendering::ui_colour::UiTint;
use crate::ui_layout::button_hint::{ButtonHintKeys, ButtonHintRules, HintBounds};
use crate::ui_layout::scaleform_text::AutoSize;
use crate::ui_layout::set_text::SetTextRules;
use crate::ui_layout::{UiLayout, UiLayoutError};

/// One hint of a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HudHint<'a> {
    /// The key's name, before the component captions it.
    pub key: &'a str,
    pub label: &'a str,
    /// A second line of the label, below the first.
    pub detail: Option<&'a str>,
    pub enabled: bool,
}

/// The hint component's faces and rules in the HUD movie, resolved once.
#[derive(Debug, Clone, PartialEq)]
pub struct HintRowSpec {
    key: TextFace,
    label: TextFace,
    label_multiline: bool,
    rules: ButtonHintRules,
    set_text: SetTextRules,
}

impl HintRowSpec {
    pub fn resolve(
        layout: &UiLayout,
        keys: &ButtonHintKeys,
        set_text: SetTextRules,
    ) -> Result<Self, UiLayoutError> {
        let rules = keys.resolve(layout)?;
        let key = TextFace::resolve(layout, &keys.key_field, Some(&rules.key_font))?;
        Ok(Self {
            key: TextFace {
                geometry: key.geometry.translated(0.0, rules.key_y_offset),
                ..key
            },
            label: TextFace::resolve(layout, &keys.label, None)?,
            label_multiline: layout.get(&keys.label)?.multiline,
            rules,
            set_text,
        })
    }

    /// Whether the label field breaks a label into lines, as a hint with a detail line needs.
    pub fn label_is_multiline(&self) -> bool {
        self.label_multiline
    }

    /// The families of the faces the row draws in.
    pub fn families(&self) -> [&str; 2] {
        [&self.key.family, &self.label.family].map(String::as_str)
    }

    /// The text items of `hints`, left to right, centred on the bar whose registration point is
    /// `bar`: per hint its key, then its label. `measure` reports how much room a text takes, which
    /// sizes each hint's fields.
    #[allow(
        clippy::too_many_arguments,
        reason = "one row's inputs, named at the call"
    )]
    pub fn items(
        &self,
        bar: (f32, f32),
        hints: &[HudHint<'_>],
        ui: &UiLayout,
        layout: &Layout,
        map: ScreenMap,
        tint: &UiTint,
        mut measure: impl FnMut(&TextItem) -> TextExtent,
    ) -> Vec<TextItem> {
        let scale = layout.scale();
        let mut box_width = |face: &TextFace, text: &str| {
            let item = face.item(face.geometry, text.to_owned(), map, tint);
            let natural = measure(&item).width / scale;
            let sized = face.geometry.auto_sized(AutoSize::Left, natural);
            sized.right - sized.left
        };
        let measured: Vec<MeasuredHint> = hints
            .iter()
            .map(|hint| {
                let key = self.rules.key_caption(hint.key);
                let label = self.label_text(ui, hint);
                let key_box = box_width(&self.key, &key);
                let label_box = box_width(&self.label, &label);
                MeasuredHint {
                    label_shift: self.rules.label_shift(key_box),
                    bounds: self.rules.row_bounds(
                        self.key.geometry.left,
                        key_box,
                        self.label.geometry.left,
                        label_box,
                    ),
                    key,
                    label,
                    alpha: self.rules.alpha(hint.enabled),
                }
            })
            .collect();
        let bounds: Vec<HintBounds> = measured.iter().map(|hint| hint.bounds).collect();
        let Some(row) = self.rules.place_row(bar.0, &bounds) else {
            return Vec::new();
        };
        measured
            .into_iter()
            .zip(row.origins)
            .flat_map(|(hint, x)| {
                let mut key =
                    self.key
                        .item(self.key.geometry.translated(x, bar.1), hint.key, map, tint);
                let mut label = self.label.item(
                    self.label.geometry.translated(x + hint.label_shift, bar.1),
                    hint.label,
                    map,
                    tint,
                );
                key.fade(hint.alpha);
                label.fade(hint.alpha);
                [key, label]
            })
            .collect()
    }

    /// The label as the hint shows it, its detail on a line of its own.
    fn label_text(&self, ui: &UiLayout, hint: &HudHint<'_>) -> String {
        let shown = |text: &str| self.rules.label_text(&self.set_text, ui, text);
        match hint.detail {
            Some(detail) => format!("{}\n{}", shown(hint.label), shown(detail)),
            None => shown(hint.label),
        }
    }
}

struct MeasuredHint {
    key: String,
    label: String,
    label_shift: f32,
    bounds: HintBounds,
    alpha: f32,
}
