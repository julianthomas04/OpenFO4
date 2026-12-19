//! The names an input timeline gives keys: the winit `KeyCode` variant names (`KeyW`,
//! `ShiftLeft`, `Tab`), limited to the physical keys of a US keyboard's main block, function row
//! and navigation block.

use winit::keyboard::KeyCode;

const KEYS: [KeyCode; 81] = [
    KeyCode::KeyA,
    KeyCode::KeyB,
    KeyCode::KeyC,
    KeyCode::KeyD,
    KeyCode::KeyE,
    KeyCode::KeyF,
    KeyCode::KeyG,
    KeyCode::KeyH,
    KeyCode::KeyI,
    KeyCode::KeyJ,
    KeyCode::KeyK,
    KeyCode::KeyL,
    KeyCode::KeyM,
    KeyCode::KeyN,
    KeyCode::KeyO,
    KeyCode::KeyP,
    KeyCode::KeyQ,
    KeyCode::KeyR,
    KeyCode::KeyS,
    KeyCode::KeyT,
    KeyCode::KeyU,
    KeyCode::KeyV,
    KeyCode::KeyW,
    KeyCode::KeyX,
    KeyCode::KeyY,
    KeyCode::KeyZ,
    KeyCode::Digit0,
    KeyCode::Digit1,
    KeyCode::Digit2,
    KeyCode::Digit3,
    KeyCode::Digit4,
    KeyCode::Digit5,
    KeyCode::Digit6,
    KeyCode::Digit7,
    KeyCode::Digit8,
    KeyCode::Digit9,
    KeyCode::F1,
    KeyCode::F2,
    KeyCode::F3,
    KeyCode::F4,
    KeyCode::F5,
    KeyCode::F6,
    KeyCode::F7,
    KeyCode::F8,
    KeyCode::F9,
    KeyCode::F10,
    KeyCode::F11,
    KeyCode::F12,
    KeyCode::Escape,
    KeyCode::Minus,
    KeyCode::Equal,
    KeyCode::Backspace,
    KeyCode::Tab,
    KeyCode::BracketLeft,
    KeyCode::BracketRight,
    KeyCode::Enter,
    KeyCode::ControlLeft,
    KeyCode::ControlRight,
    KeyCode::Semicolon,
    KeyCode::Quote,
    KeyCode::Backquote,
    KeyCode::ShiftLeft,
    KeyCode::ShiftRight,
    KeyCode::Backslash,
    KeyCode::Comma,
    KeyCode::Period,
    KeyCode::Slash,
    KeyCode::AltLeft,
    KeyCode::AltRight,
    KeyCode::Space,
    KeyCode::CapsLock,
    KeyCode::Home,
    KeyCode::End,
    KeyCode::PageUp,
    KeyCode::PageDown,
    KeyCode::Insert,
    KeyCode::Delete,
    KeyCode::ArrowUp,
    KeyCode::ArrowDown,
    KeyCode::ArrowLeft,
    KeyCode::ArrowRight,
];

/// The name a timeline writes for `code`.
pub fn key_name(code: KeyCode) -> String {
    format!("{code:?}")
}

/// The key a timeline names, `None` for a name outside the supported keys.
pub fn key_from_name(name: &str) -> Option<KeyCode> {
    KEYS.iter().copied().find(|code| key_name(*code) == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_supported_key_reads_back_from_its_name() {
        for code in KEYS {
            assert_eq!(key_from_name(&key_name(code)), Some(code), "{code:?}");
        }
    }

    #[test]
    fn names_are_the_key_code_variants_and_case_sensitive() {
        assert_eq!(key_from_name("KeyW"), Some(KeyCode::KeyW));
        assert_eq!(key_from_name("ShiftLeft"), Some(KeyCode::ShiftLeft));
        assert_eq!(key_from_name("keyw"), None);
        assert_eq!(key_from_name("W"), None);
        assert_eq!(key_from_name("Numpad1"), None);
    }
}
