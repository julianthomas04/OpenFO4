//! The Pip-Boy key (Tab), matched to measurements of vanilla Fallout 4: the menu opens or closes
//! when the key is released, not when it goes down; a hold that reaches the light delay while
//! the key is down opens nothing, and its release does nothing to the menu. Pure: key events,
//! frame times and the host's answers in, what the release does out. [`follow`] is the one entry
//! point for everything that can start, end or cancel a press, so the window loop, the replay
//! and the frame loop decide the same way and a test can drive them without a GPU.

use std::time::Duration;

use winit::keyboard::KeyCode;

use crate::assets::ini::{GameIni, IniError, IniKey};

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
            light_delay: ini.duration_or_built_in(LIGHT_DELAY, DEFAULT_LIGHT_DELAY)?,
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
pub(crate) struct TabEvent {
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
            light_delay: settings.light_delay(),
            press: Press::Up,
        }
    }

    /// A key event of Tab while the game takes the keyboard. A repeat is not a new press and never
    /// restarts a hold; a synthetic event is the platform's guess at a key across a focus change
    /// and cancels the press, as a focus change must not open or close the menu. A second real
    /// press without a release in between (a release that was never seen) starts a new hold; no
    /// measurement covers it.
    pub fn key_event(&mut self, event: TabEvent, menu_open: bool) -> Option<PipboyKeyEnd> {
        match (event.is_synthetic, event.is_repeat, event.is_pressed) {
            (true, _, _) => self.cancel(),
            (false, true, _) => {}
            (false, false, true) => self.pressed(menu_open),
            (false, false, false) => return self.released(menu_open),
        }
        None
    }

    fn pressed(&mut self, menu_open: bool) {
        self.press = if menu_open {
            Press::Closing
        } else {
            Press::Opening(None)
        };
    }

    /// Counts a frame that took `frame` towards the hold. The first frame after the press counts
    /// as 0, whatever its length: the hold is then reached at the first frame that starts the
    /// delay after the first frame did, never before the key has been down that long. A hold of
    /// 300.1 ms with the delay at 0.30 s therefore opens, as in the original (3 of 3), and the
    /// light came 0.31 to 0.34 s after the press. The sim's ready key counts the frame in which
    /// the press arrived in full instead, because the 0.45 s holster hold was measured with that
    /// rule; the two differ by up to one frame and are not unified (see `sim/ready_weapon.rs`).
    /// The frame time is the game's, so a replay with a fixed step counts as the live game does.
    /// Vanilla toggles the Pip-Boy light when the hold reaches the delay; the light is not
    /// simulated. Which of `fPipboyLightDelay` and `fKeyboardRepeatDelay`, both 0.30, governs it
    /// is not decided.
    fn advance(&mut self, frame: Duration) {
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

    /// A press the open container screen took (it closes on the press): its release, whenever it
    /// comes, opens and closes nothing.
    fn swallow(&mut self) {
        self.press = Press::Spent;
    }

    /// Forgets the press without acting: its release can no longer be seen (the window lost the
    /// focus, a menu took the key) or the menu changed under it.
    fn cancel(&mut self) {
        self.press = Press::Up;
    }
}

/// What the Pip-Boy key needs from the renderer state.
pub(super) trait PipboyKeyHost {
    fn pipboy_key_mut(&mut self) -> &mut PipboyKey;
    fn menu_open(&self) -> bool;
    /// Whether a menu other than the Pip-Boy takes Tab on its press (the container screen closes on it).
    fn menu_takes_tab_press(&self) -> bool;
    /// Whether the keyboard drives the game: no menu, loading screen or preview takes it.
    fn keyboard_live(&self) -> bool;
    fn open_menu(&mut self);
    fn close_menu(&mut self);
    /// A key of the replay while the Pip-Boy is open.
    fn give_to_open_pipboy(&mut self, code: KeyCode, pressed: bool);
    /// A key of the replay while the Pip-Boy is closed.
    fn give_to_game(&mut self, code: KeyCode, pressed: bool);
}

/// Everything that starts, ends or cancels a press of Tab.
#[derive(Copy, Clone, Debug)]
pub(crate) enum PipboyKeyInput {
    Tab(TabEvent),
    /// A drawn frame of this length begins.
    Frame(Duration),
    FocusLost,
    /// The menu opened or closed, by this key or another.
    MenuChanged,
    /// The developer window took a Tab event, so the release may never be seen.
    DeveloperWindowTookTab,
}

/// Follows `input`; returns whether the Pip-Boy key took a Tab event (only [`PipboyKeyInput::Tab`]
/// can). While the game does not take the keyboard a press is forgotten at once and a Tab goes on
/// to the menus.
pub(super) fn follow(host: &mut impl PipboyKeyHost, input: PipboyKeyInput) -> bool {
    let live = host.keyboard_live();
    match input {
        PipboyKeyInput::Tab(_) | PipboyKeyInput::Frame(_) if !live => {
            host.pipboy_key_mut().cancel();
            false
        }
        PipboyKeyInput::Tab(event)
            if event.is_pressed && !event.is_synthetic && host.menu_takes_tab_press() =>
        {
            if !event.is_repeat {
                host.pipboy_key_mut().swallow();
            }
            false
        }
        PipboyKeyInput::Tab(event) => {
            let menu_open = host.menu_open();
            match host.pipboy_key_mut().key_event(event, menu_open) {
                Some(PipboyKeyEnd::Open) => host.open_menu(),
                Some(PipboyKeyEnd::Close) => host.close_menu(),
                None => {}
            }
            true
        }
        PipboyKeyInput::Frame(frame) => {
            host.pipboy_key_mut().advance(frame);
            false
        }
        PipboyKeyInput::FocusLost
        | PipboyKeyInput::MenuChanged
        | PipboyKeyInput::DeveloperWindowTookTab => {
            host.pipboy_key_mut().cancel();
            false
        }
    }
}

/// A key event of the window or the replay: Tab goes to the Pip-Boy key. Returns whether it took
/// the event.
pub(super) fn route_tab(host: &mut impl PipboyKeyHost, code: KeyCode, event: TabEvent) -> bool {
    code == KeyCode::Tab && follow(host, PipboyKeyInput::Tab(event))
}

/// The developer window consumed a key event.
pub(super) fn developer_window_took(host: &mut impl PipboyKeyHost, code: KeyCode) {
    if code == KeyCode::Tab {
        follow(host, PipboyKeyInput::DeveloperWindowTookTab);
    }
}

/// A key as the window would deliver it, for the replay: Tab to the Pip-Boy key, other keys to
/// the Pip-Boy while it is open, else to the game.
pub(super) fn inject_key(host: &mut impl PipboyKeyHost, code: KeyCode, pressed: bool) {
    let event = TabEvent {
        is_pressed: pressed,
        is_repeat: false,
        is_synthetic: false,
    };
    if route_tab(host, code, event) {
        return;
    }
    if host.menu_open() {
        host.give_to_open_pipboy(code, pressed);
    } else {
        host.give_to_game(code, pressed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DELAY: Duration = Duration::from_millis(300);
    const FRAME: Duration = Duration::from_millis(16);

    fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    fn tab(is_pressed: bool) -> TabEvent {
        TabEvent {
            is_pressed,
            is_repeat: false,
            is_synthetic: false,
        }
    }

    fn settings() -> PipboyKeySettings {
        PipboyKeySettings { light_delay: DELAY }
    }

    /// A host that records what reached it and opens or closes its menu as asked.
    struct Host {
        key: PipboyKey,
        open: bool,
        live: bool,
        takes_tab: bool,
        log: Vec<&'static str>,
    }

    impl Host {
        fn new() -> Self {
            Self {
                key: PipboyKey::new(settings()),
                open: false,
                live: true,
                takes_tab: false,
                log: Vec::new(),
            }
        }

        fn tab(&mut self, is_pressed: bool) -> bool {
            route_tab(self, KeyCode::Tab, tab(is_pressed))
        }

        fn frame(&mut self, frame: Duration) {
            follow(self, PipboyKeyInput::Frame(frame));
        }

        /// The player holds Tab for `held` after a first frame, in frames of 16 ms and a rest.
        fn hold(&mut self, held: Duration) {
            self.frame(FRAME);
            let mut left = held;
            while left > FRAME {
                self.frame(FRAME);
                left -= FRAME;
            }
            self.frame(left);
        }

        /// Another key opens or closes the menu, as the model's open flag follows.
        fn menu_toggled_by_another_key(&mut self) {
            self.open = !self.open;
            follow(self, PipboyKeyInput::MenuChanged);
        }
    }

    impl PipboyKeyHost for Host {
        fn pipboy_key_mut(&mut self) -> &mut PipboyKey {
            &mut self.key
        }

        fn menu_open(&self) -> bool {
            self.open
        }

        fn menu_takes_tab_press(&self) -> bool {
            self.takes_tab
        }

        fn keyboard_live(&self) -> bool {
            self.live
        }

        fn open_menu(&mut self) {
            self.open = true;
            self.log.push("open");
        }

        fn close_menu(&mut self) {
            self.open = false;
            self.log.push("close");
        }

        fn give_to_open_pipboy(&mut self, _code: KeyCode, _pressed: bool) {
            self.log.push("to pipboy");
        }

        fn give_to_game(&mut self, _code: KeyCode, _pressed: bool) {
            self.log.push("to game");
        }
    }

    #[test]
    fn a_press_alone_neither_opens_nor_closes() {
        let mut host = Host::new();
        assert!(host.tab(true));
        host.hold(ms(100));
        assert_eq!(host.log, Vec::<&str>::new());
    }

    #[test]
    fn a_release_below_the_light_delay_opens_a_closed_menu() {
        for held_ms in [50, 100, 299] {
            let mut host = Host::new();
            host.tab(true);
            host.hold(ms(held_ms));
            host.tab(false);
            assert_eq!(host.log, ["open"], "{held_ms} ms");
        }
    }

    #[test]
    fn a_hold_that_reaches_the_light_delay_opens_nothing() {
        let mut host = Host::new();
        host.tab(true);
        host.hold(ms(300));
        host.tab(false);
        assert_eq!(host.log, Vec::<&str>::new());
        assert!(!host.open);
    }

    #[test]
    fn a_hold_counts_the_frames_not_the_wall_time_between_events() {
        let mut host = Host::new();
        host.tab(true);
        host.frame(FRAME);
        for _ in 0..18 {
            host.frame(FRAME);
        }
        host.tab(false);
        assert_eq!(host.log, ["open"], "18 frames of 16 ms after the first");
        host.open = false;
        host.log.clear();
        host.tab(true);
        host.frame(FRAME);
        for _ in 0..19 {
            host.frame(FRAME);
        }
        host.tab(false);
        assert_eq!(
            host.log,
            Vec::<&str>::new(),
            "19 frames of 16 ms after the first"
        );
    }

    #[test]
    fn the_first_frame_after_the_press_counts_as_nothing_however_long_it_is() {
        let mut host = Host::new();
        host.tab(true);
        host.frame(Duration::from_secs(1));
        host.tab(false);
        assert_eq!(host.log, ["open"]);
    }

    #[test]
    fn a_release_closes_an_open_menu_whatever_the_hold() {
        for held_ms in [50, 300, 600, 5000] {
            let mut host = Host::new();
            host.open = true;
            host.tab(true);
            host.hold(ms(held_ms));
            host.tab(false);
            assert_eq!(host.log, ["close"], "{held_ms} ms");
        }
    }

    #[test]
    fn repeats_neither_press_nor_restart_the_hold() {
        let mut host = Host::new();
        host.tab(true);
        host.frame(FRAME);
        host.frame(ms(250));
        let repeat = TabEvent {
            is_repeat: true,
            ..tab(true)
        };
        assert!(route_tab(&mut host, KeyCode::Tab, repeat));
        host.frame(ms(60));
        host.tab(false);
        assert_eq!(host.log, Vec::<&str>::new(), "the hold went on past 0.30 s");
    }

    #[test]
    fn a_synthetic_event_cancels_the_press() {
        let mut host = Host::new();
        host.tab(true);
        let synthetic = TabEvent {
            is_synthetic: true,
            ..tab(true)
        };
        route_tab(&mut host, KeyCode::Tab, synthetic);
        host.tab(false);
        assert_eq!(host.log, Vec::<&str>::new());
    }

    #[test]
    fn a_release_without_a_press_does_nothing() {
        let mut host = Host::new();
        host.tab(false);
        host.open = true;
        host.tab(false);
        assert_eq!(host.log, Vec::<&str>::new());
    }

    #[test]
    fn a_release_acts_once() {
        let mut host = Host::new();
        host.tab(true);
        host.frame(FRAME);
        host.tab(false);
        host.open = false;
        host.tab(false);
        assert_eq!(host.log, ["open"]);
    }

    #[test]
    fn a_menu_that_changed_under_the_press_swallows_the_release() {
        let mut opened_under = Host::new();
        opened_under.tab(true);
        opened_under.menu_toggled_by_another_key();
        opened_under.tab(false);
        assert_eq!(opened_under.log, Vec::<&str>::new());

        let mut closed_under = Host::new();
        closed_under.open = true;
        closed_under.tab(true);
        closed_under.menu_toggled_by_another_key();
        closed_under.tab(false);
        assert_eq!(closed_under.log, Vec::<&str>::new());
    }

    #[test]
    fn a_menu_that_opened_and_closed_again_under_the_press_still_swallows_the_release() {
        let mut host = Host::new();
        host.tab(true);
        host.menu_toggled_by_another_key();
        host.menu_toggled_by_another_key();
        host.tab(false);
        assert_eq!(host.log, Vec::<&str>::new());

        let mut closing = Host::new();
        closing.open = true;
        closing.tab(true);
        closing.menu_toggled_by_another_key();
        closing.menu_toggled_by_another_key();
        closing.tab(false);
        assert_eq!(closing.log, Vec::<&str>::new());
    }

    #[test]
    fn a_game_that_stops_taking_the_keyboard_forgets_the_press_at_the_next_frame() {
        let mut host = Host::new();
        host.tab(true);
        host.live = false;
        host.frame(FRAME);
        host.live = true;
        host.tab(false);
        assert_eq!(host.log, Vec::<&str>::new());
    }

    #[test]
    fn a_tab_event_while_the_game_does_not_take_the_keyboard_goes_on_and_forgets_the_press() {
        let mut host = Host::new();
        host.tab(true);
        host.live = false;
        assert!(!host.tab(false), "the menus get the event");
        host.live = true;
        host.tab(false);
        assert_eq!(host.log, Vec::<&str>::new());
    }

    #[test]
    fn losing_the_focus_forgets_the_press() {
        for open in [false, true] {
            let mut host = Host::new();
            host.open = open;
            host.tab(true);
            follow(&mut host, PipboyKeyInput::FocusLost);
            host.tab(false);
            assert_eq!(host.log, Vec::<&str>::new(), "menu open: {open}");
        }
    }

    #[test]
    fn a_tab_event_the_developer_window_took_forgets_the_press() {
        let mut host = Host::new();
        host.tab(true);
        developer_window_took(&mut host, KeyCode::Tab);
        host.tab(false);
        assert_eq!(host.log, Vec::<&str>::new());
    }

    #[test]
    fn another_key_the_developer_window_took_leaves_the_press() {
        let mut host = Host::new();
        host.tab(true);
        developer_window_took(&mut host, KeyCode::KeyW);
        host.tab(false);
        assert_eq!(host.log, ["open"]);
    }

    #[test]
    fn only_tab_is_the_pipboy_key() {
        let mut host = Host::new();
        host.tab(true);
        assert!(!route_tab(&mut host, KeyCode::KeyW, tab(false)));
        host.tab(false);
        assert_eq!(host.log, ["open"], "a release of W is no release of Tab");
    }

    #[test]
    fn the_replay_sends_tab_to_the_pipboy_key_and_other_keys_to_the_menu_that_is_up() {
        let mut host = Host::new();
        inject_key(&mut host, KeyCode::Tab, true);
        host.frame(FRAME);
        inject_key(&mut host, KeyCode::Tab, false);
        inject_key(&mut host, KeyCode::KeyW, true);
        host.open = false;
        inject_key(&mut host, KeyCode::KeyW, false);
        assert_eq!(host.log, ["open", "to pipboy", "to game"]);
    }

    /// The open container screen: it takes the press (and closes on it), the host then clears the
    /// flag as the screen closes.
    fn container_screen_closed_by(host: &mut Host) {
        host.takes_tab = false;
        follow(host, PipboyKeyInput::MenuChanged);
    }

    #[test]
    fn a_tab_press_the_container_screen_takes_is_left_to_it_and_its_release_opens_nothing() {
        let mut host = Host::new();
        host.takes_tab = true;

        assert!(
            !host.tab(true),
            "the press goes on to the screen, which closes on it"
        );
        container_screen_closed_by(&mut host);
        host.frame(FRAME);
        assert!(host.tab(false));

        assert!(host.log.is_empty(), "{:?}", host.log);
        assert!(!host.open);
    }

    #[test]
    fn the_release_of_a_swallowed_press_opens_nothing_even_when_the_screen_is_still_up() {
        let mut host = Host::new();
        host.takes_tab = true;

        host.tab(true);
        host.frame(FRAME);
        host.takes_tab = false;
        host.tab(false);

        assert!(host.log.is_empty(), "{:?}", host.log);
    }

    #[test]
    fn a_later_tab_press_after_a_swallowed_one_opens_the_pipboy_as_usual() {
        let mut host = Host::new();
        host.takes_tab = true;
        host.tab(true);
        container_screen_closed_by(&mut host);
        host.tab(false);

        host.tab(true);
        host.hold(ms(50));
        host.tab(false);

        assert_eq!(host.log, ["open"]);
    }

    #[test]
    fn a_swallowed_release_does_not_leak_into_the_next_press_when_another_key_comes_between() {
        let mut host = Host::new();
        host.takes_tab = true;
        host.tab(true);
        container_screen_closed_by(&mut host);
        // Tab stays down while another menu key goes down and up.
        inject_key(&mut host, KeyCode::KeyQ, true);
        inject_key(&mut host, KeyCode::KeyQ, false);
        host.tab(false);
        assert!(
            host.log
                .iter()
                .all(|entry| *entry != "open" && *entry != "close")
        );

        host.tab(true);
        host.hold(ms(50));
        host.tab(false);

        assert_eq!(host.log.iter().filter(|entry| **entry == "open").count(), 1);
        assert!(host.open);
    }

    #[test]
    fn the_release_of_a_swallowed_press_does_not_close_a_pipboy_opened_meanwhile() {
        let mut host = Host::new();
        host.takes_tab = true;
        host.tab(true);
        container_screen_closed_by(&mut host);
        host.menu_toggled_by_another_key();
        assert!(host.open);

        host.tab(false);

        assert!(host.open, "{:?}", host.log);
    }

    #[test]
    fn a_press_the_container_screen_takes_replaces_a_press_still_pending_from_before() {
        let mut host = Host::new();
        host.tab(true);
        host.takes_tab = true;
        host.tab(true);

        host.tab(false);

        assert!(host.log.is_empty(), "{:?}", host.log);
        assert!(!host.open);
    }

    #[test]
    fn a_repeat_of_a_tab_the_container_screen_holds_is_left_to_it() {
        let mut host = Host::new();
        host.takes_tab = true;
        host.tab(true);
        let repeat = TabEvent {
            is_pressed: true,
            is_repeat: true,
            is_synthetic: false,
        };

        assert!(!route_tab(&mut host, KeyCode::Tab, repeat));
        assert!(host.log.is_empty(), "{:?}", host.log);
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
