//! The Pip-Boy key (Tab), matched to measurements of vanilla Fallout 4: the menu opens or closes
//! when the key is released, not when it goes down; a hold that reaches the light delay while
//! the key is down opens nothing, and its release does nothing to the menu. Pure: presses,
//! releases and frame starts in, what the release does out. The sim applies the result like it
//! does for any other Pip-Boy action.

use std::time::Duration;

use crate::assets::ini::{GameIni, IniError, IniKey};

use super::pick_settings::delay_or;

const LIGHT_DELAY: IniKey = IniKey::new("Controls", "fPipboyLightDelay");

/// `fPipboyLightDelay` as read in the running game's console; none of the game's INIs sets it.
/// Holds of 50, 100 and 300 ms opened the menu at their release and a hold of 600 ms did not (it
/// lit the light while the key was down, 0.31 to 0.34 s after the press), so the hold at which
/// the release stops opening lies between 0.30 and 0.60 s.
const DEFAULT_LIGHT_DELAY: Duration = Duration::from_millis(300);

/// How long Tab may stay down and still open the menu. Only [`PipboyKeySettings::from_ini`]
/// builds one, so the delay is above 0.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct PipboyKeySettings {
    light_delay: Duration,
}

impl PipboyKeySettings {
    /// A delay no INI sets takes the value read in the original's console, with a note in the
    /// log; one that is set must be a finite number of seconds above 0.
    pub fn from_ini(ini: &GameIni) -> Result<Self, IniError> {
        Ok(Self {
            light_delay: delay_or(ini, LIGHT_DELAY, DEFAULT_LIGHT_DELAY)?,
        })
    }

    /// The hold, counted in frames from the first frame after the press, from which a release no
    /// longer opens the menu: `fPipboyLightDelay`.
    pub const fn light_delay(&self) -> Duration {
        self.light_delay
    }
}

/// A key event of Tab as the window delivers it.
#[derive(Copy, Clone, Debug)]
pub(super) struct TabEvent {
    pub is_pressed: bool,
    pub is_repeat: bool,
    pub is_synthetic: bool,
}

/// What the release of Tab does to the menu.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub(super) enum PipboyKeyEnd {
    Open,
    Close,
}

#[derive(Copy, Clone, PartialEq, Debug, Default)]
enum Press {
    #[default]
    Up,
    /// Down with the menu closed, counting towards the light delay: `None` until the first frame
    /// after the press, then the time the frames since have taken.
    Opening(Option<Duration>),
    /// Down with the menu open: the release closes it, however long the key was down (measured:
    /// holds of 600 ms close it too).
    Closing,
    /// Down, and the hold reached the light delay: the release does nothing.
    Spent,
}

#[derive(Debug)]
pub(super) struct PipboyKey {
    light_delay: Duration,
    press: Press,
}

impl PipboyKey {
    pub fn new(settings: PipboyKeySettings) -> Self {
        Self {
            light_delay: settings.light_delay,
            press: Press::Up,
        }
    }

    /// A key event of Tab while the game takes the keyboard. A repeat is not a new press; a
    /// synthetic event is the platform's guess at a key across a focus change and cancels the
    /// press, as a focus change must not open or close the menu.
    pub fn key_event(&mut self, event: TabEvent, menu_open: bool) -> Option<PipboyKeyEnd> {
        match (event.is_synthetic, event.is_repeat, event.is_pressed) {
            (true, _, _) => self.cancel(),
            (false, true, _) => {}
            (false, false, true) => self.pressed(menu_open),
            (false, false, false) => return self.released(menu_open),
        }
        None
    }

    /// The key went down (not a repeat) with the menu open or closed.
    fn pressed(&mut self, menu_open: bool) {
        self.press = if menu_open {
            Press::Closing
        } else {
            Press::Opening(None)
        };
    }

    /// Counts a frame that took `frame` towards the hold, the way the carry hold counts: the
    /// time before the first frame after the press does not count. The frame time is the
    /// game's, so a replay with a fixed step counts as the live game does. Vanilla toggles the
    /// Pip-Boy light when the hold reaches the delay; the light is not simulated. Which of
    /// `fPipboyLightDelay` and `fKeyboardRepeatDelay`, both 0.30, governs it is not decided.
    pub fn advance(&mut self, frame: Duration) {
        if let Press::Opening(counted) = self.press {
            let held = counted.map_or(Duration::ZERO, |held| held + frame);
            self.press = if held >= self.light_delay {
                Press::Spent
            } else {
                Press::Opening(Some(held))
            };
        }
    }

    /// The key went up with the menu open or closed. A press that began in the other state, for
    /// instance one the menu opened or closed under, does nothing.
    fn released(&mut self, menu_open: bool) -> Option<PipboyKeyEnd> {
        match std::mem::take(&mut self.press) {
            Press::Opening(_) if !menu_open => Some(PipboyKeyEnd::Open),
            Press::Closing if menu_open => Some(PipboyKeyEnd::Close),
            _ => None,
        }
    }

    /// Forgets the press without acting: its release can no longer be seen (the window lost the
    /// focus, a menu took the key) or the menu changed under it.
    pub fn cancel(&mut self) {
        self.press = Press::Up;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DELAY: Duration = Duration::from_millis(300);

    fn tab(is_pressed: bool, is_repeat: bool, is_synthetic: bool) -> TabEvent {
        TabEvent {
            is_pressed,
            is_repeat,
            is_synthetic,
        }
    }

    fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    fn key() -> PipboyKey {
        PipboyKey::new(PipboyKeySettings { light_delay: DELAY })
    }

    /// A key pressed with the menu closed and past its first frame, which counts nothing.
    fn opening() -> PipboyKey {
        let mut key = key();
        key.pressed(false);
        key.advance(ms(16));
        key
    }

    #[test]
    fn a_release_below_the_light_delay_opens_a_closed_menu() {
        for held_ms in [50, 100, 299] {
            let mut key = opening();
            key.advance(ms(held_ms));
            assert_eq!(
                key.released(false),
                Some(PipboyKeyEnd::Open),
                "{held_ms} ms"
            );
        }
    }

    #[test]
    fn a_hold_that_reaches_the_light_delay_in_a_frame_opens_nothing() {
        let mut key = opening();
        key.advance(ms(299));
        key.advance(ms(1));
        assert_eq!(key.released(false), None);
    }

    #[test]
    fn a_hold_counts_the_frames_not_the_wall_time_between_events() {
        let mut key = opening();
        for _ in 0..17 {
            key.advance(ms(16));
        }
        assert_eq!(key.released(false), Some(PipboyKeyEnd::Open));
        let mut long = opening();
        for _ in 0..19 {
            long.advance(ms(16));
        }
        assert_eq!(long.released(false), None);
    }

    #[test]
    fn a_release_closes_an_open_menu_whatever_the_hold() {
        for held_ms in [50, 300, 600, 5000] {
            let mut key = key();
            key.pressed(true);
            key.advance(ms(16));
            key.advance(ms(held_ms));
            assert_eq!(
                key.released(true),
                Some(PipboyKeyEnd::Close),
                "{held_ms} ms"
            );
        }
    }

    #[test]
    fn key_events_follow_a_tap_of_tab_and_ignore_repeats() {
        let mut key = key();
        assert_eq!(key.key_event(tab(true, false, false), false), None);
        key.advance(ms(16));
        assert_eq!(key.key_event(tab(true, true, false), false), None);
        key.advance(ms(400));
        assert_eq!(key.key_event(tab(true, true, false), false), None);
        assert_eq!(key.key_event(tab(false, false, false), false), None);
        assert_eq!(key.key_event(tab(true, false, false), false), None);
        key.advance(ms(16));
        key.advance(ms(100));
        assert_eq!(
            key.key_event(tab(false, false, false), false),
            Some(PipboyKeyEnd::Open)
        );
    }

    #[test]
    fn a_synthetic_event_cancels_the_press() {
        let mut key = key();
        key.key_event(tab(true, false, false), false);
        key.key_event(tab(true, false, true), false);
        assert_eq!(key.key_event(tab(false, false, false), false), None);
    }

    #[test]
    fn a_release_acts_once() {
        let mut key = opening();
        assert_eq!(key.released(false), Some(PipboyKeyEnd::Open));
        assert_eq!(key.released(false), None);
    }

    #[test]
    fn a_release_without_a_press_does_nothing() {
        assert_eq!(key().released(false), None);
        assert_eq!(key().released(true), None);
    }

    #[test]
    fn a_menu_that_changed_under_the_press_swallows_the_release() {
        let mut opened_under = opening();
        assert_eq!(opened_under.released(true), None);
        let mut closed_under = key();
        closed_under.pressed(true);
        assert_eq!(closed_under.released(false), None);
    }

    #[test]
    fn a_cancelled_press_does_nothing_at_its_release() {
        let mut opening = opening();
        opening.cancel();
        assert_eq!(opening.released(false), None);
        let mut closing = key();
        closing.pressed(true);
        closing.cancel();
        assert_eq!(closing.released(true), None);
    }

    #[test]
    fn a_new_press_starts_a_new_hold() {
        let mut key = opening();
        key.advance(ms(400));
        key.pressed(false);
        key.advance(ms(16));
        key.advance(ms(100));
        assert_eq!(key.released(false), Some(PipboyKeyEnd::Open));
    }

    fn ini(text: &str) -> GameIni {
        GameIni::from_texts([text])
    }

    #[test]
    fn the_light_delay_is_the_value_read_in_the_game_unless_an_ini_sets_it() {
        let settings = PipboyKeySettings::from_ini(&ini("")).unwrap();
        assert_eq!(settings.light_delay(), Duration::from_millis(300));
        let set = PipboyKeySettings::from_ini(&ini("[Controls]\nfPipboyLightDelay=0.5\n")).unwrap();
        assert_eq!(set.light_delay(), Duration::from_millis(500));
    }

    #[test]
    fn a_light_delay_that_is_not_above_zero_is_an_error_naming_it() {
        for value in ["0", "-1", "abc"] {
            let error = PipboyKeySettings::from_ini(&ini(&format!(
                "[Controls]\nfPipboyLightDelay={value}\n"
            )))
            .unwrap_err();
            assert!(
                error.to_string().contains("fPipboyLightDelay"),
                "{value}: {error}"
            );
        }
    }
}
