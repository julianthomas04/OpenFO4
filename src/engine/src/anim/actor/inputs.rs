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
    /// This tick's turn input, in `[-1, 1]`: 1 is a full turn right, the most one tick can ask.
    pub turn_input: f32,
    /// This tick's pitch input, in `[-1, 1]`: 1 is a full look up, the most one tick can ask.
    pub pitch_input: f32,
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
    /// Play the animation of a furniture (its record's keyword form keys), entered by the event
    /// its graph names; ignored while the actor already uses one.
    EnterFurniture {
        keywords: Vec<String>,
    },
    LeaveFurniture,
    /// A graph event for the furniture graph in the slot, sent at the next tick; warned about and
    /// dropped while the actor uses no furniture.
    FurnitureEvent(&'static str),
    PipboyOpen,
    PipboyClose,
    Jump,
}
