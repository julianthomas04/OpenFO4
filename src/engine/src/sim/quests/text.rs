//! Quest text with tokens: `<Alias=Name>` and `<Global=Name>` are replaced where the state
//! knows the value and left as they stand where it does not.

/// What the tokens of a text read.
pub(crate) trait TokenValues {
    fn global(&self, name: &str) -> Option<String>;
    fn alias(&self, name: &str) -> Option<String>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ResolvedText {
    pub(crate) text: String,
    /// The tokens left in the text, as written.
    pub(crate) unresolved: Vec<String>,
}

/// The text of a global as quest text shows it: a whole value without a fraction.
pub(crate) fn format_global(value: f32) -> String {
    if value.fract() == 0.0 && value.abs() < 1.0e9 {
        let whole = if value == 0.0 { 0.0 } else { value };
        format!("{whole:.0}")
    } else {
        value.to_string()
    }
}

pub(crate) fn resolve_tokens(text: &str, values: &dyn TokenValues) -> ResolvedText {
    let mut out = String::with_capacity(text.len());
    let mut unresolved = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        let after = &rest[open..];
        let Some(close) = after.find('>') else {
            rest = after;
            break;
        };
        // A `<` inside the brackets opens the real token; what stands before it is plain text.
        if let Some(inner_open) = after[1..close].rfind('<') {
            out.push_str(&after[..=inner_open]);
            rest = &after[inner_open + 1..];
            continue;
        }
        let token = &after[..=close];
        match token_value(&token[1..token.len() - 1], values) {
            TokenOutcome::Value(value) => out.push_str(&value),
            TokenOutcome::Unknown => {
                out.push_str(token);
                unresolved.push(token.to_owned());
            }
            TokenOutcome::NotAToken => out.push_str(token),
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    ResolvedText {
        text: out,
        unresolved,
    }
}

enum TokenOutcome {
    Value(String),
    /// A token the values cannot answer, or of a kind this does not know.
    Unknown,
    /// Angle brackets around something with no `=`.
    NotAToken,
}

fn token_value(inner: &str, values: &dyn TokenValues) -> TokenOutcome {
    let Some((kind, name)) = inner.split_once('=') else {
        return TokenOutcome::NotAToken;
    };
    let kind = kind.trim();
    let name = name.trim();
    let value = if kind.eq_ignore_ascii_case("global") {
        values.global(name)
    } else if kind.eq_ignore_ascii_case("alias") {
        values.alias(name)
    } else {
        None
    };
    value.map_or(TokenOutcome::Unknown, TokenOutcome::Value)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixed;

    impl TokenValues for Fixed {
        fn global(&self, name: &str) -> Option<String> {
            (name == "Count").then(|| "3".to_owned())
        }

        fn alias(&self, name: &str) -> Option<String> {
            (name == "Boss").then(|| "Kellogg".to_owned())
        }
    }

    #[test]
    fn known_tokens_are_replaced_whatever_their_kind_is_cased_like() {
        let resolved = resolve_tokens("Kill <Alias=Boss> <global=Count> times", &Fixed);

        assert_eq!(resolved.text, "Kill Kellogg 3 times");
        assert_eq!(resolved.unresolved, Vec::<String>::new());
    }

    #[test]
    fn unknown_tokens_stay_visible_and_are_listed() {
        let resolved = resolve_tokens("Find <Alias=Nobody> and <Global=Missing>", &Fixed);

        assert_eq!(resolved.text, "Find <Alias=Nobody> and <Global=Missing>");
        assert_eq!(resolved.unresolved, ["<Alias=Nobody>", "<Global=Missing>"]);
    }

    #[test]
    fn a_token_of_another_kind_stays_and_is_listed() {
        let resolved = resolve_tokens("<Rank=Boss>", &Fixed);

        assert_eq!(resolved.text, "<Rank=Boss>");
        assert_eq!(resolved.unresolved, ["<Rank=Boss>"]);
    }

    #[test]
    fn brackets_that_are_no_token_are_plain_text() {
        let resolved = resolve_tokens("a <b> c < d <Alias=Boss", &Fixed);

        assert_eq!(resolved.text, "a <b> c < d <Alias=Boss");
        assert_eq!(resolved.unresolved, Vec::<String>::new());
    }

    #[test]
    fn a_whole_global_has_no_fraction() {
        assert_eq!(format_global(5.0), "5");
        assert_eq!(format_global(2.5), "2.5");
    }

    #[test]
    fn a_stray_bracket_before_a_token_stays_text_and_the_token_resolves() {
        let resolved = resolve_tokens("a < b <Global=Count> <<Global=Count>>", &Fixed);

        assert_eq!(resolved.text, "a < b 3 <3>");
    }
}
