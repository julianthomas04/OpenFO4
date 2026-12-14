//! The names a family of behavior graphs reads its inputs from and reports through. The names are
//! the graphs' interface; every value is the actor's own, converted here into graph units.

use super::outputs::FootMark;

/// How an actor's signals and commands reach one family of behavior graphs, and how the graphs'
/// events and annotations come back. A name no loaded graph declares is skipped.
#[derive(Clone, Copy, Debug)]
pub struct GraphBindings {
    pub locomotion: LocomotionBindings,
    pub look: LookBindings,
    /// Variables written with a fixed value every tick (e.g. which perspective the graph runs in).
    pub constants: &'static [(&'static str, f32)],
    pub weapon: WeaponBindings,
    pub pipboy: PipboyBindings,
    pub annotations: AnnotationBindings,
    /// Root graph variables named this prefix plus a movement type's name hold the state that the
    /// graphs' state tags select that movement type with.
    pub movement_type_prefix: &'static str,
}

#[derive(Clone, Copy, Debug)]
pub struct LocomotionBindings {
    /// Variables that receive the horizontal speed in graph units.
    pub speed_variables: &'static [&'static str],
    /// Graph speed units per engine unit.
    pub speed_scale: f32,
    /// Time constant of the speed smoothing, seconds; the graphs do not smooth speed themselves.
    pub speed_smoothing_seconds: f32,
    /// Graph speed above which the actor counts as moving.
    pub moving_threshold: f32,
    /// Variables that receive the direction of travel as a fraction of a turn.
    pub direction_variables: &'static [&'static str],
    pub moving_sync: &'static str,
    pub move_start: &'static str,
    pub move_stop: &'static str,
    pub sprint_variable: &'static str,
    pub sprint_sync: &'static str,
    pub sprint_start: &'static str,
    pub sprint_stop: &'static str,
    pub sneak_variable: &'static str,
    pub sneak_start: &'static str,
    pub sneak_stop: &'static str,
    /// Set while the actor is in the air.
    pub airborne_variable: &'static str,
    pub jump_sync: &'static str,
    /// Values of `jump_sync` on the ground and while falling.
    pub jump_sync_grounded: i32,
    pub jump_sync_falling: i32,
    /// Sent when the actor jumps, standing or moving.
    pub jump_start: &'static str,
    /// Sent when the actor leaves the ground without jumping.
    pub jump_fall: &'static str,
    pub jump_land: &'static str,
}

#[derive(Clone, Copy, Debug)]
pub struct LookBindings {
    /// Variables that receive the tick's turn input in graph units (positive turns right).
    pub turn_input_variables: &'static [&'static str],
    /// Variables that receive the tick's pitch input in graph units (positive looks up).
    pub pitch_input_variables: &'static [&'static str],
    /// Graph units of the input variables at a full input of 1.
    pub input_scale: f32,
    /// Variables that receive the turn rate in graph units with the opposite sign (positive turns
    /// left).
    pub turn_left_rate_variables: &'static [&'static str],
    /// Graph units of the rate variables per radian per second.
    pub rate_scale: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct WeaponBindings {
    /// Read by a weapon graph when it activates: how its draw starts.
    pub draw_state_sync: &'static str,
    /// `draw_state_sync` for a normal draw. A weapon that comes back from the Pip-Boy leaves the
    /// variable at the graphs' initial value.
    pub draw_sync_normal: i32,
    pub equip: &'static str,
    pub unequip: &'static str,
    /// Raised by the graph when the weapon reaches the hand, and again when the draw ends.
    pub shown: &'static str,
    /// How many `shown` events a draw raises before it is complete; the fast draw after the Pip-Boy
    /// raises as many.
    pub shown_events_per_draw: u32,
    /// Raised by the graph when the weapon leaves the hand.
    pub hidden: &'static [&'static str],
    /// Raised by the graph when the sheathe ends; also sent to the unarmed graph swapped in then.
    pub base_state: &'static str,
}

#[derive(Clone, Copy, Debug)]
pub struct PipboyBindings {
    pub open: &'static str,
    pub close: &'static str,
    /// Raised by the graph once the Pip-Boy is fully raised.
    pub raised: &'static str,
    /// Raised or annotated by the lowering animation once the graph may be swapped back.
    pub lowered: &'static str,
}

#[derive(Clone, Copy, Debug)]
pub struct AnnotationBindings {
    pub footsteps: &'static [(&'static str, FootMark)],
    /// Prefixes of annotations and graph events that play the sound named by the rest.
    pub sound_prefixes: &'static [&'static str],
}
