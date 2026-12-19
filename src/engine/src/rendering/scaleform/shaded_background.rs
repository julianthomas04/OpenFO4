//! The shaded background a component declares in its movie: the game renders it with a native
//! shader the movie only names (`ShadedBackgroundMethod` "Shader", type "normal"), so the engine
//! draws one flat translucent rectangle. This reads the declaration; each menu draws the
//! rectangle in the look it was measured to have.

use std::sync::Once;

use crate::ui_layout::{LiteralKey, UiLayout, UiLayoutError, key_check_fields};

const SHADER_METHOD: &str = "Shader";
const NORMAL_TYPE: &str = "normal";

pub(crate) struct BackdropKeys {
    pub(crate) shows: LiteralKey,
    pub(crate) method: LiteralKey,
    pub(crate) kind: LiteralKey,
}

key_check_fields!(BackdropKeys {
    shows,
    method,
    kind
});

/// The backdrop keys of the component whose setting literals start with `$prefix`.
macro_rules! backdrop_keys {
    ($movie:expr, $prefix:expr) => {
        $crate::rendering::scaleform::shaded_background::BackdropKeys {
            shows: $crate::ui_layout::LiteralKey::flags(
                $movie,
                concat!($prefix, ".bUseShadedBackground="),
                1,
            ),
            method: $crate::ui_layout::LiteralKey::texts(
                $movie,
                concat!($prefix, ".ShadedBackgroundMethod="),
                1,
            ),
            kind: $crate::ui_layout::LiteralKey::texts(
                $movie,
                concat!($prefix, ".ShadedBackgroundType="),
                1,
            ),
        }
    };
}
pub(crate) use backdrop_keys;

/// A component's backdrop: the one kind the engine draws, so nothing to hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BackdropSpec;

impl BackdropSpec {
    /// `None` when the component draws no backdrop; an error naming the literal when the flag is
    /// missing or malformed, or when the method or the type is not the one the engine draws.
    pub(crate) fn resolve(
        layout: &UiLayout,
        keys: &BackdropKeys,
    ) -> Result<Option<Self>, UiLayoutError> {
        if !layout.lit_flag(&keys.shows, 0)? {
            return Ok(None);
        }
        for (key, drawn) in [(&keys.method, SHADER_METHOD), (&keys.kind, NORMAL_TYPE)] {
            let value = layout.lit_string(key, 0)?;
            if value != drawn {
                return Err(UiLayoutError::unresolved(
                    key.movie,
                    key.path,
                    format!(
                        "the shaded background '{value}' is not the '{drawn}' the engine draws"
                    ),
                ));
            }
        }
        Ok(Some(Self))
    }

    /// Like [`Self::resolve`], but a component that does not declare the flag at all has no
    /// backdrop (logged once) instead of failing; a declared flag is checked as strictly.
    pub(crate) fn resolve_when_declared(
        layout: &UiLayout,
        keys: &BackdropKeys,
    ) -> Result<Option<Self>, UiLayoutError> {
        static WARNED: Once = Once::new();
        match Self::resolve(layout, keys) {
            Err(UiLayoutError::MissingKey { movie, key, .. }) if key == keys.shows.path => {
                WARNED.call_once(|| {
                    tracing::warn!(
                        "UI layout movie '{movie}' does not declare '{key}': no shaded background is drawn"
                    );
                });
                Ok(None)
            }
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui_layout::test_support::{literal, synthesized_layout};
    use serde_json::json;

    const PREFIX: &str = "Fixture.setProp#Comp";

    fn keys() -> BackdropKeys {
        backdrop_keys!("Fixture", "Fixture.setProp#Comp")
    }

    fn layout_of(shows: &serde_json::Value, method: &str, kind: &str) -> UiLayout {
        let overlay = json!({"literals": {
            format!("{PREFIX}.bUseShadedBackground="): literal(shows),
            format!("{PREFIX}.ShadedBackgroundMethod="): literal(&json!(method)),
            format!("{PREFIX}.ShadedBackgroundType="): literal(&json!(kind)),
        }});
        synthesized_layout(&[&keys()], &[("Fixture", overlay)])
    }

    fn layout_without_the_flag() -> UiLayout {
        let mut documents = crate::ui_layout::test_support::synthesized_documents(&[&keys()], &[]);
        let movie: serde_json::Value = serde_json::from_str(&documents.movies["Fixture"]).unwrap();
        let mut movie = movie;
        movie["literals"]
            .as_object_mut()
            .unwrap()
            .remove(&format!("{PREFIX}.bUseShadedBackground="));
        documents
            .movies
            .insert("Fixture".to_owned(), movie.to_string());
        documents.layout()
    }

    #[test]
    fn a_component_without_a_shaded_background_has_none() {
        let layout = layout_of(&json!(false), "Shader", "normal");
        assert_eq!(BackdropSpec::resolve(&layout, &keys()).unwrap(), None);
    }

    #[test]
    fn the_shader_method_of_the_normal_type_is_the_one_the_engine_draws() {
        let layout = layout_of(&json!(true), "Shader", "normal");
        assert_eq!(
            BackdropSpec::resolve(&layout, &keys()).unwrap(),
            Some(BackdropSpec)
        );
    }

    #[test]
    fn another_method_or_type_is_refused_naming_its_literal() {
        let method = BackdropSpec::resolve(&layout_of(&json!(true), "Blur", "normal"), &keys());
        let message = method.unwrap_err().to_string();
        assert!(message.contains("ShadedBackgroundMethod"), "{message}");
        assert!(message.contains("Blur"), "{message}");
        let kind = BackdropSpec::resolve(&layout_of(&json!(true), "Shader", "inverted"), &keys());
        let message = kind.unwrap_err().to_string();
        assert!(message.contains("ShadedBackgroundType"), "{message}");
    }

    #[test]
    fn a_missing_flag_is_an_error_naming_it_where_the_component_must_declare_one() {
        let message = BackdropSpec::resolve(&layout_without_the_flag(), &keys())
            .unwrap_err()
            .to_string();
        assert!(message.contains("bUseShadedBackground"), "{message}");
    }

    #[test]
    fn a_missing_flag_means_no_backdrop_where_declaring_one_is_optional() {
        let layout = layout_without_the_flag();
        assert_eq!(
            BackdropSpec::resolve_when_declared(&layout, &keys()).unwrap(),
            None
        );
    }

    #[test]
    fn a_declared_flag_is_checked_as_strictly_where_declaring_one_is_optional() {
        let malformed = layout_of(&json!("yes"), "Shader", "normal");
        let message = BackdropSpec::resolve_when_declared(&malformed, &keys())
            .unwrap_err()
            .to_string();
        assert!(message.contains("bUseShadedBackground"), "{message}");
        let unsupported = layout_of(&json!(true), "Blur", "normal");
        let message = BackdropSpec::resolve_when_declared(&unsupported, &keys())
            .unwrap_err()
            .to_string();
        assert!(message.contains("ShadedBackgroundMethod"), "{message}");
        let declared = layout_of(&json!(true), "Shader", "normal");
        assert_eq!(
            BackdropSpec::resolve_when_declared(&declared, &keys()).unwrap(),
            Some(BackdropSpec)
        );
    }
}
