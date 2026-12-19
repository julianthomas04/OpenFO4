//! Modifiers that only touch variables and events. Pose-refinement modifiers never get here.

use super::{Ctx, NodeData, deactivate as deactivate_node, handle_event as deliver, visit};
use crate::anim::behavior::expr::AssignTarget;
use crate::anim::behavior::format::{EventRangeMode, ExpressionEventMode};
use crate::anim::behavior::graph::{
    ENABLE, ExpressionNode, NodeId, NodeKind, damping_params, every_n_params, false_to_true_params,
    interp_params, is_active_params, range_params, timer_params,
};
use crate::anim::behavior::names::EventId;

#[derive(Clone, Copy, Debug, Default)]
pub(in crate::anim::behavior) struct ExpressionMemory {
    was_true: bool,
    sent: bool,
}

#[derive(Clone, Debug)]
pub(in crate::anim::behavior) enum ModifierState {
    Stateless,
    Toggle {
        on: bool,
    },
    Timer {
        elapsed: f32,
        fired: bool,
    },
    Damping {
        damped: f32,
        error_sum: f32,
        previous_error: f32,
    },
    Edges {
        previous: [bool; 3],
    },
    /// Events counted since the counter started or last sent, and how many it sends on.
    Counter {
        count: i32,
        threshold: i32,
    },
    Range(Option<usize>),
    Expressions(Vec<ExpressionMemory>),
}

impl ModifierState {
    pub fn new(kind: &NodeKind) -> Self {
        match kind {
            NodeKind::EventDriven { .. } => Self::Toggle { on: false },
            NodeKind::Timer { .. } => Self::Timer {
                elapsed: 0.0,
                fired: false,
            },
            NodeKind::Damping { .. } => Self::Damping {
                damped: 0.0,
                error_sum: 0.0,
                previous_error: 0.0,
            },
            NodeKind::EventOnFalseToTrue(_) => Self::Edges {
                previous: [false; 3],
            },
            // Activation draws the real threshold; see `events_before_send`.
            NodeKind::EventEveryN { .. } => Self::Counter {
                count: 0,
                threshold: 1,
            },
            NodeKind::EventsFromRange(_) => Self::Range(None),
            NodeKind::EvaluateExpression(list) => {
                Self::Expressions(vec![ExpressionMemory::default(); list.len()])
            }
            _ => Self::Stateless,
        }
    }
}

fn state<'s>(ctx: &'s mut Ctx<'_>, id: NodeId) -> &'s mut ModifierState {
    match &mut ctx.states[id.index()].data {
        NodeData::Modifier(state) => state,
        other => unreachable!("node {id:?} is not a modifier: {other:?}"),
    }
}

fn enabled(ctx: &Ctx<'_>, id: NodeId) -> bool {
    ctx.param(id, ENABLE) != 0.0
}

fn flag(ctx: &Ctx<'_>, id: NodeId, param: usize) -> bool {
    ctx.param(id, param) != 0.0
}

/// Activates, runs and deactivates `modifier` in one go.
fn run_once(ctx: &mut Ctx<'_>, modifier: Option<NodeId>) {
    if let Some(modifier) = modifier {
        let run_modifiers = std::mem::replace(&mut ctx.run_modifiers, true);
        visit(ctx, modifier, 0.0);
        deactivate_node(ctx, modifier);
        ctx.run_modifiers = run_modifiers;
    }
}

/// Whether modifier `id` may run its own logic now, and if so marks it as run this tick. The mark
/// survives deactivation: a modifier deactivated and activated again within one tick (a state
/// left and re-entered by events) is started again but does not run a second time that tick.
fn claim_run(ctx: &mut Ctx<'_>, id: NodeId) -> bool {
    if !ctx.run_modifiers {
        return false;
    }
    let tick = ctx.tick;
    let state = &mut ctx.states[id.index()];
    if state.last_run_tick == tick {
        return false;
    }
    state.last_run_tick = tick;
    true
}

/// How many checked events the next send of an every-N-events modifier waits for: its
/// `numberOfEventsBeforeSend`, or with `randomizeNumberOfEvents` a uniform draw from
/// `minimumNumberOfEventsBeforeSend` to that number, both included, from the instance's random
/// source. Counts below 1 are taken as 1, since an event is needed to send at all.
fn events_before_send(ctx: &mut Ctx<'_>, id: NodeId) -> i32 {
    let most = (ctx.param(id, every_n_params::COUNT) as i32).max(1);
    if !flag(ctx, id, every_n_params::RANDOMIZE) {
        return most;
    }
    let least = (ctx.param(id, every_n_params::MINIMUM) as i32).max(1);
    if least > most {
        ctx.warn_node(id, "every-n-minimum", || {
            format!(
                "minimumNumberOfEventsBeforeSend {least} exceeds numberOfEventsBeforeSend {most}; \
                 sending after {most} events"
            )
        });
        return most;
    }
    let span = (most - least + 1) as usize;
    least + ctx.rng.below(span) as i32
}

fn write_is_active(ctx: &mut Ctx<'_>, id: NodeId, active: bool) {
    for slot in 0..is_active_params::OUTPUTS.len() {
        let inverted = flag(ctx, id, is_active_params::FIRST_INVERT + slot);
        ctx.write_output(id, slot, if active == inverted { 0.0 } else { 1.0 });
    }
}

fn assign_variables(ctx: &mut Ctx<'_>, id: NodeId) {
    // Outputs and their values share the slot order: floatVariable1..4 then intVariable1..4.
    for slot in 0..8 {
        let value = ctx.param(id, 1 + slot);
        ctx.write_output(id, slot, value);
    }
}

pub(super) fn activate(ctx: &mut Ctx<'_>, id: NodeId, kind: &NodeKind) {
    *state(ctx, id) = ModifierState::new(kind);
    match kind {
        NodeKind::EventDriven {
            active_by_default, ..
        } => {
            *state(ctx, id) = ModifierState::Toggle {
                on: *active_by_default,
            }
        }
        NodeKind::Damping { .. } => {
            let damped = ctx
                .output_slot(id, 0)
                .and_then(|slot| ctx.vars.get(slot).as_scalar())
                .unwrap_or(0.0);
            *state(ctx, id) = ModifierState::Damping {
                damped,
                error_sum: 0.0,
                previous_error: 0.0,
            };
        }
        NodeKind::EventOnFalseToTrue(_) => {
            let previous = [0, 1, 2].map(|slot| flag(ctx, id, false_to_true_params::slot(slot).1));
            *state(ctx, id) = ModifierState::Edges { previous };
        }
        NodeKind::EventEveryN { .. } => {
            let threshold = events_before_send(ctx, id);
            *state(ctx, id) = ModifierState::Counter {
                count: 0,
                threshold,
            };
        }
        NodeKind::IsActive => write_is_active(ctx, id, true),
        NodeKind::AssignVariables if enabled(ctx, id) => assign_variables(ctx, id),
        NodeKind::ModifyOnce { on_activate, .. } if enabled(ctx, id) => run_once(ctx, *on_activate),
        _ => {}
    }
}

pub(super) fn deactivate(ctx: &mut Ctx<'_>, id: NodeId, kind: &NodeKind) {
    match kind {
        NodeKind::EventOnDeactivate(Some(event)) if enabled(ctx, id) => ctx.raise(*event),
        NodeKind::ModifyOnce { on_deactivate, .. } if enabled(ctx, id) => {
            run_once(ctx, *on_deactivate);
        }
        NodeKind::IsActive => write_is_active(ctx, id, false),
        _ => {}
    }
}

pub(super) fn advance(ctx: &mut Ctx<'_>, id: NodeId, kind: &NodeKind, dt: f32) {
    if !enabled(ctx, id) {
        return;
    }
    match kind {
        NodeKind::ModifierList { modifiers } => {
            for &modifier in modifiers {
                visit(ctx, modifier, dt);
            }
        }
        NodeKind::EventDriven { modifier, .. } => {
            if let (ModifierState::Toggle { on: true }, Some(modifier)) =
                (state(ctx, id).clone(), *modifier)
            {
                visit(ctx, modifier, dt);
            }
        }
        // Lists and event-driven wrappers only route; the modifiers that compute run once per tick.
        _ if !claim_run(ctx, id) => {}
        NodeKind::Timer { alarm, repeat } => advance_timer(ctx, id, *alarm, *repeat, dt),
        NodeKind::EvaluateExpression(list) => evaluate_expressions(ctx, id, list),
        NodeKind::Damping { scalar: true } => advance_damping(ctx, id, dt),
        NodeKind::InterpValue => {
            // Moves from source toward target at `gain` per second; with source and result bound
            // to the same variable this is exponential smoothing.
            let source = ctx.param(id, interp_params::SOURCE);
            let target = ctx.param(id, interp_params::TARGET);
            let step = (ctx.param(id, interp_params::GAIN) * dt).clamp(0.0, 1.0);
            ctx.write_output(id, 0, source + (target - source) * step);
        }
        NodeKind::IsActive => write_is_active(ctx, id, true),
        NodeKind::EventOnFalseToTrue(events) => {
            let ModifierState::Edges { previous } = state(ctx, id).clone() else {
                return;
            };
            let mut current = previous;
            for (slot, event) in events.iter().enumerate() {
                let (enable, value) = false_to_true_params::slot(slot);
                current[slot] = flag(ctx, id, value);
                if let Some(event) = event
                    && flag(ctx, id, enable)
                    && current[slot]
                    && !previous[slot]
                {
                    ctx.raise(*event);
                }
            }
            *state(ctx, id) = ModifierState::Edges { previous: current };
        }
        NodeKind::EventsFromRange(ranges) => {
            let input = ctx.param(id, range_params::INPUT);
            let current = if input < ctx.param(id, range_params::LOWER_BOUND) {
                None
            } else {
                ranges.iter().position(|range| input <= range.upper_bound)
            };
            let ModifierState::Range(previous) = state(ctx, id).clone() else {
                return;
            };
            if let Some(index) = current
                && let Some(event) = ranges[index].event
                && (ranges[index].mode == EventRangeMode::SendWhenInRange || previous != current)
            {
                ctx.raise(event);
            }
            *state(ctx, id) = ModifierState::Range(current);
        }
        _ => {}
    }
}

fn advance_timer(ctx: &mut Ctx<'_>, id: NodeId, alarm: Option<EventId>, repeat: bool, dt: f32) {
    let alarm_time = ctx.param(id, timer_params::ALARM_TIME);
    let ModifierState::Timer { elapsed, fired } = state(ctx, id).clone() else {
        return;
    };
    let mut elapsed = elapsed + dt;
    let mut fired = fired;
    if !fired && elapsed >= alarm_time {
        if let Some(alarm) = alarm {
            ctx.raise(alarm);
        }
        // A zero alarm time would fire every pass; it fires once instead.
        if repeat && alarm_time > 0.0 {
            elapsed -= alarm_time;
        } else {
            fired = true;
        }
    }
    *state(ctx, id) = ModifierState::Timer { elapsed, fired };
}

/// Discrete PID controller driving `dampedValue` towards `rawValue`. The gains apply once per graph
/// update with no time factor, and a zero or negative step is no update: in vanilla captures at about
/// 40 and 30 frames per second the look sway rises and decays in the same number of frames, not the
/// same number of seconds.
fn advance_damping(ctx: &mut Ctx<'_>, id: NodeId, dt: f32) {
    if dt <= 0.0 {
        return;
    }
    let ModifierState::Damping {
        damped,
        error_sum,
        previous_error,
    } = state(ctx, id).clone()
    else {
        return;
    };
    let error = ctx.param(id, damping_params::RAW) - damped;
    let error_sum = error_sum + error;
    let damped = damped
        + ctx.param(id, damping_params::KP) * error
        + ctx.param(id, damping_params::KI) * error_sum
        + ctx.param(id, damping_params::KD) * (error - previous_error);
    *state(ctx, id) = ModifierState::Damping {
        damped,
        error_sum,
        previous_error: error,
    };
    ctx.write_output(id, 0, damped);
}

fn evaluate_expressions(ctx: &mut Ctx<'_>, id: NodeId, list: &[ExpressionNode]) {
    let ModifierState::Expressions(memory) = state(ctx, id) else {
        return;
    };
    let mut memory = std::mem::take(memory);
    for (expression, memory) in list.iter().zip(&mut memory) {
        let value = expression
            .statement
            .value
            .eval(ctx.vars, &|event| ctx.event_delivered(event));
        match expression.statement.target {
            Some(AssignTarget::Value(slot)) => {
                ctx.store(id, slot, value);
            }
            Some(AssignTarget::Event(event)) => {
                let is_true = value != 0.0;
                let send = match expression.event_mode {
                    ExpressionEventMode::SendOnce => is_true && !memory.sent,
                    ExpressionEventMode::SendOnTrue => is_true,
                    ExpressionEventMode::SendOnFalseToTrue => is_true && !memory.was_true,
                    ExpressionEventMode::SendEveryFrameOnceTrue => is_true || memory.sent,
                };
                if send {
                    ctx.raise(event);
                    memory.sent = true;
                }
                memory.was_true = is_true;
            }
            None => {}
        }
    }
    *state(ctx, id) = ModifierState::Expressions(memory);
}

pub(super) fn handle_event(ctx: &mut Ctx<'_>, id: NodeId, kind: &NodeKind, event: EventId) {
    if !enabled(ctx, id) {
        return;
    }
    match kind {
        NodeKind::ModifierList { modifiers } => {
            for &modifier in modifiers {
                deliver(ctx, modifier, event);
            }
        }
        NodeKind::EventDriven {
            modifier,
            activate,
            deactivate,
            ..
        } => {
            let ModifierState::Toggle { on } = state(ctx, id).clone() else {
                return;
            };
            let on = if Some(event) == *activate {
                true
            } else if Some(event) == *deactivate {
                false
            } else {
                on
            };
            *state(ctx, id) = ModifierState::Toggle { on };
            if on && let Some(modifier) = *modifier {
                deliver(ctx, modifier, event);
            }
        }
        NodeKind::EventEveryN { check, send } if Some(event) == *check => {
            let ModifierState::Counter { count, threshold } = *state(ctx, id) else {
                return;
            };
            let count = count + 1;
            let next = if count >= threshold {
                if let Some(send) = *send {
                    ctx.raise(send);
                }
                ModifierState::Counter {
                    count: 0,
                    threshold: events_before_send(ctx, id),
                }
            } else {
                ModifierState::Counter { count, threshold }
            };
            *state(ctx, id) = next;
        }
        _ => {}
    }
}
