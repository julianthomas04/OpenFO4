/// What the actor's body does this tick, in engine terms.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LocomotionSignals {
    /// Horizontal speed, engine units per second.
    pub speed: f32,
    /// Direction of travel relative to the facing, as a fraction of a turn clockwise from
    /// forward in `[0, 1)`: 0 forward, 0.25 right, 0.5 back, 0.75 left.
    pub direction: f32,
    pub grounded: bool,
    pub sneaking: bool,
    pub sprinting: bool,
    /// Radians per second; positive turns right.
    pub turn_rate: f32,
    /// Radians per second; positive looks up.
    pub pitch_rate: f32,
}

/// Something the actor decides to do; the animator plays it as the graphs allow.
#[derive(Clone, Debug, PartialEq)]
pub enum ActorCommand {
    /// Take the equipped weapon in hand.
    Draw,
    /// Put the weapon in hand away; it stays equipped.
    Sheathe,
    /// Equip a weapon (its record's keyword form keys) and draw it.
    Equip {
        keywords: Vec<String>,
    },
    Unequip,
    PipboyOpen,
    PipboyClose,
    Jump,
}
