use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::game_flow::Phase;
use crate::rendering::voice_lines::{LineFailure, StartedLine};
use crate::sim::scenes::{LinePlayer, SoundWaitEnd, SoundWaitToken, VoiceLineRequest};

static NEXT_LINE_TOKEN: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy)]
pub(in crate::rendering) struct LineFrame {
    pub(in crate::rendering) phase: Phase,
    pub(in crate::rendering) released: bool,
    pub(in crate::rendering) menu_open: bool,
    pub(in crate::rendering) dt: f32,
}

pub(in crate::rendering) struct LineStart {
    pub(in crate::rendering) token: SoundWaitToken,
    pub(in crate::rendering) request: VoiceLineRequest,
}

pub(in crate::rendering) struct LineBatch {
    pub(in crate::rendering) cuts: Vec<u64>,
    pub(in crate::rendering) starts: Vec<LineStart>,
}

#[derive(Default)]
pub(in crate::rendering) struct LineWaits {
    pending: Vec<LineStart>,
    starting: BTreeSet<SoundWaitToken>,
    active: BTreeMap<SoundWaitToken, StartedLine>,
    cuts: Vec<u64>,
    ends: Vec<(SoundWaitToken, SoundWaitEnd)>,
    seen_world: bool,
}

pub(in crate::rendering) fn audio_gate(phase: Phase, released: bool) -> bool {
    phase.in_world() && released
}

impl LineWaits {
    pub(in crate::rendering) fn enqueue(&mut self, request: VoiceLineRequest) -> SoundWaitToken {
        let token = SoundWaitToken(NEXT_LINE_TOKEN.fetch_add(1, Ordering::Relaxed));
        assert_ne!(token.0, 0, "scene line tokens exhausted");
        self.pending.push(LineStart { token, request });
        token
    }

    pub(in crate::rendering) fn cancel(&mut self, token: SoundWaitToken) {
        if let Some(line) = self.active.remove(&token) {
            self.cuts.extend(line.instance);
        } else if let Some(index) = self.pending.iter().position(|start| start.token == token) {
            self.pending.remove(index);
        } else if !self.starting.remove(&token) {
            return;
        }
        self.ends.push((token, SoundWaitEnd::Cut));
    }

    pub(in crate::rendering) fn drain_ends(&mut self) -> Vec<(SoundWaitToken, SoundWaitEnd)> {
        std::mem::take(&mut self.ends)
    }

    pub(in crate::rendering) fn advance(&mut self, frame: LineFrame) {
        if !audio_gate(frame.phase, frame.released) || !(frame.dt > 0.0) {
            return;
        }
        let ends = &mut self.ends;
        self.active.retain(|token, line| {
            if frame.menu_open && line.pauses_in_menus {
                return true;
            }
            if let Some(duration) = &mut line.duration {
                *duration -= frame.dt;
                if *duration <= 0.0 {
                    ends.push((*token, SoundWaitEnd::Finished));
                    return false;
                }
            }
            true
        });
    }

    pub(in crate::rendering) fn take_batch(&mut self, frame: LineFrame) -> LineBatch {
        let cuts = std::mem::take(&mut self.cuts);
        let starts = if audio_gate(frame.phase, frame.released) {
            std::mem::take(&mut self.pending)
        } else {
            Vec::new()
        };
        self.starting.extend(starts.iter().map(|start| start.token));
        LineBatch { cuts, starts }
    }

    pub(in crate::rendering) fn finish_start(
        &mut self,
        token: SoundWaitToken,
        result: Result<StartedLine, LineFailure>,
    ) {
        if !self.starting.remove(&token) {
            if let Ok(line) = result
                && let Some(id) = line.instance
                && self
                    .active
                    .get(&token)
                    .is_none_or(|active| active.instance != Some(id))
            {
                self.cuts.push(id);
            }
            return;
        }
        match result {
            Ok(line) => {
                self.active.insert(token, line);
            }
            Err(_) => self.ends.push((token, SoundWaitEnd::Refused)),
        }
    }

    pub(in crate::rendering) fn cut_all(&mut self) {
        self.ends.extend(
            self.pending
                .drain(..)
                .map(|start| (start.token, SoundWaitEnd::Refused)),
        );
        self.ends.extend(
            std::mem::take(&mut self.starting)
                .into_iter()
                .map(|token| (token, SoundWaitEnd::Refused)),
        );
        for (token, line) in std::mem::take(&mut self.active) {
            self.cuts.extend(line.instance);
            self.ends.push((token, SoundWaitEnd::Refused));
        }
    }

    pub(in crate::rendering) fn observe_world(&mut self, in_world: bool) {
        self.seen_world |= in_world;
    }

    pub(in crate::rendering) fn cut_on_world_exit(&mut self) {
        if self.seen_world {
            self.cut_all();
            self.seen_world = false;
        }
    }
}

impl LinePlayer for LineWaits {
    fn play_line(&mut self, request: VoiceLineRequest) -> SoundWaitToken {
        self.enqueue(request)
    }

    fn stop_line(&mut self, token: SoundWaitToken) {
        self.cancel(token);
    }

    fn take_line_ends(&mut self) -> Vec<(SoundWaitToken, SoundWaitEnd)> {
        self.drain_ends()
    }
}

#[cfg(test)]
#[path = "line_waits_tests.rs"]
mod tests;
