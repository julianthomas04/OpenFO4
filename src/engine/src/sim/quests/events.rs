//! What the quest system reports: script events for the script side, notices for the engine, and
//! the one sink both queues fill through.

use std::fmt;

use super::keys::{AliasKey, FormRef, LocationKey, QuestKey, ScriptRef};
use crate::utils::warn_once;

/// A queue this long means its consumer stopped draining.
const QUEUE_WARN_LEN: usize = 10_000;

#[derive(Clone, Debug, PartialEq)]
pub struct QuestEventRecord {
    /// Starts at 0, +1 per recorded event, never reused in a session.
    pub seq: u64,
    pub event: QuestEvent,
}

#[derive(Clone, Debug, PartialEq)]
pub enum QuestEvent {
    /// The quest started. `story` is the story event that started it, `None` for a start by a
    /// script, a debug switch or new game.
    Started {
        quest: QuestKey,
        story: Option<StoryEvent>,
    },
    Stopped {
        quest: QuestKey,
    },
    /// Progress was cleared by a reset.
    Reset {
        quest: QuestKey,
    },
    /// One element entered an alias; a collection gives one event per added reference.
    AliasFilled {
        alias: AliasKey,
        target: AliasTarget,
    },
    /// One element left an alias, one event per removed reference.
    AliasCleared {
        alias: AliasKey,
        target: AliasTarget,
    },
    /// A stage was set. `entries` are the indices (0-based, record order) of the stage's log
    /// entries whose conditions passed. `startup` is whether the quest's start set it as one of
    /// its startup stages.
    StageSet {
        quest: QuestKey,
        stage: u16,
        entries: Vec<u32>,
        startup: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum AliasTarget {
    Ref(ScriptRef),
    Location(LocationKey),
}

/// What the engine shows the player (HUD, Pip-Boy); scripts have no handler for these.
///
/// ASSUMED order, not measured in the original game: the notices come out in the order the
/// operations ran, and nothing sorts them. A start gives `Started` before the notices of its
/// startup stages. One stage set gives `LogUpdated` for its shown entry, then the `Completed` or
/// `Failed` that entry causes. `ObjectiveChanged` comes from the call that changes the objective;
/// the fragment of a stage runs after the stage set, so its objective notices follow the stage's
/// own. A repeated stage gives `LogUpdated` again but `Completed` or `Failed` only once.
#[derive(Clone, Debug, PartialEq)]
pub enum QuestNotice {
    Started {
        quest: QuestKey,
    },
    Completed {
        quest: QuestKey,
    },
    Failed {
        quest: QuestKey,
    },
    ObjectiveChanged {
        quest: QuestKey,
        objective: u16,
        state: ObjectiveFlags,
        forced: bool,
    },
    /// A stage set picked a log entry to show. Sent for every shown entry, also one without
    /// text: the data holds 8138 text-less entries among 9058, 296 of them with the complete or
    /// fail flag, so an empty entry is the shown entry for the flags. Whether vanilla announces
    /// an empty entry is not measured; the reader tells it by
    /// [`SimWorld::quest_log_text`](crate::sim::SimWorld::quest_log_text) giving `None`. Sent
    /// before the `Completed` or `Failed` the same entry causes.
    LogUpdated {
        quest: QuestKey,
        stage: u16,
        entry: u32,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ObjectiveFlags {
    pub displayed: bool,
    pub completed: bool,
    pub failed: bool,
}

/// The four-character event code, e.g. `*b"SCPT"`, `*b"CLOC"`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StoryEventCode(pub [u8; 4]);

/// A story event by the member names `GetEventData` and the from-event fills use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoryEvent {
    pub code: StoryEventCode,
    pub r1: Option<ScriptRef>,
    pub r2: Option<ScriptRef>,
    pub l1: Option<LocationKey>,
    pub l2: Option<LocationKey>,
    /// Keyword form key (SCPT: the keyword the event was sent with).
    pub k1: Option<String>,
    /// A form with its record type (spell, faction, weapon, item base and so on).
    pub f1: Option<FormRef>,
    /// Int values; a Bool handler parameter is 0 or 1 here.
    pub v1: Option<i32>,
    pub v2: Option<i32>,
}

impl StoryEvent {
    /// The reference member a from-event alias names, if the event carries it.
    pub(crate) fn reference(&self, member: AliasEventMember) -> Option<&ScriptRef> {
        match member {
            AliasEventMember::Ref1 => self.r1.as_ref(),
            AliasEventMember::Ref2 => self.r2.as_ref(),
            AliasEventMember::Loc1 | AliasEventMember::Loc2 | AliasEventMember::AnyReference => {
                None
            }
        }
    }

    /// The location member a from-event alias names, if the event carries it.
    pub(crate) fn location(&self, member: AliasEventMember) -> Option<&LocationKey> {
        match member {
            AliasEventMember::Loc1 => self.l1.as_ref(),
            AliasEventMember::Loc2 => self.l2.as_ref(),
            AliasEventMember::Ref1 | AliasEventMember::Ref2 | AliasEventMember::AnyReference => {
                None
            }
        }
    }
}

/// The member of the starting event a from-event alias takes, read from its data code (`ALFD`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AliasEventMember {
    Ref1,
    Ref2,
    Loc1,
    Loc2,
    /// The data value `0x7FFFFFFF`, see `rules::any_event_member_candidates`.
    AnyReference,
}

impl AliasEventMember {
    /// The data value that names no member but "any" (439 aliases, all reference aliases under
    /// dialogue and hello events).
    const ANY_DATA: u32 = 0x7FFF_FFFF;

    /// The member the stored data code names. `None` for data that is missing, not four bytes, or
    /// a name no alias takes: the data holds only `R1`, `R2`, `L1`, `L2` and `0x7FFFFFFF`, and the
    /// event's `K1`, `V1`, `V2` and `F1` are not references or locations.
    pub(crate) fn from_data(data: Option<&[u8]>) -> Option<Self> {
        let bytes: [u8; 4] = data?.try_into().ok()?;
        if u32::from_le_bytes(bytes) == Self::ANY_DATA {
            return Some(Self::AnyReference);
        }
        match bytes {
            [b'R', b'1', 0, 0] => Some(Self::Ref1),
            [b'R', b'2', 0, 0] => Some(Self::Ref2),
            [b'L', b'1', 0, 0] => Some(Self::Loc1),
            [b'L', b'2', 0, 0] => Some(Self::Loc2),
            _ => None,
        }
    }
}

impl fmt::Display for AliasEventMember {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Ref1 => "R1",
            Self::Ref2 => "R2",
            Self::Loc1 => "L1",
            Self::Loc2 => "L2",
            Self::AnyReference => "any reference",
        })
    }
}

/// Both queues. Every operation queues through [`script`](Self::script) and
/// [`notice`](Self::notice) only, so the recording switch and the numbering live here.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct EventSink {
    script_events: Vec<QuestEventRecord>,
    recording: bool,
    next_seq: u64,
    notices: Vec<QuestNotice>,
}

impl EventSink {
    /// Records the event with the next sequence number while recording is on; nothing otherwise.
    pub(crate) fn script(&mut self, event: QuestEvent) {
        if !self.recording {
            return;
        }
        self.script_events.push(QuestEventRecord {
            seq: self.next_seq,
            event,
        });
        self.next_seq += 1;
        warn_when_long(self.script_events.len(), "script events");
    }

    pub(crate) fn notice(&mut self, notice: QuestNotice) {
        self.notices.push(notice);
        warn_when_long(self.notices.len(), "notices");
    }

    pub(crate) fn set_recording(&mut self, enabled: bool) {
        self.recording = enabled;
    }

    #[cfg(test)]
    pub(crate) fn next_seq(&self) -> u64 {
        self.next_seq
    }

    pub(crate) fn has_script_events(&self) -> bool {
        !self.script_events.is_empty()
    }

    pub(crate) fn script_event_count(&self) -> usize {
        self.script_events.len()
    }

    pub(crate) fn drain_script_events(&mut self) -> Vec<QuestEventRecord> {
        std::mem::take(&mut self.script_events)
    }

    pub(crate) fn drain_notices(&mut self) -> Vec<QuestNotice> {
        std::mem::take(&mut self.notices)
    }
}

/// Never drops: a lost event would leave the consumer's view of the quests wrong for good.
fn warn_when_long(len: usize, queue: &'static str) {
    if len > QUEUE_WARN_LEN {
        warn_once(&format!("quests: {queue} queue long"), || {
            format!("quests: the {queue} queue holds {len} entries; is its consumer draining it?")
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stopped(quest: &str) -> QuestEvent {
        QuestEvent::Stopped {
            quest: QuestKey::new(quest),
        }
    }

    #[test]
    fn nothing_is_recorded_while_recording_is_off_but_notices_still_queue() {
        let mut sink = EventSink::default();

        sink.script(stopped("Q1"));
        sink.notice(QuestNotice::Completed {
            quest: QuestKey::new("Q1"),
        });

        assert_eq!(sink.drain_script_events(), []);
        assert_eq!(sink.next_seq(), 0);
        assert_eq!(sink.drain_notices().len(), 1);
    }

    #[test]
    fn recorded_events_are_numbered_from_zero_without_gaps_across_drains() {
        let mut sink = EventSink::default();
        sink.set_recording(true);

        sink.script(stopped("Q1"));
        sink.script(stopped("Q2"));
        let first = sink.drain_script_events();
        sink.script(stopped("Q3"));
        let second = sink.drain_script_events();

        let seqs: Vec<u64> = first
            .iter()
            .chain(&second)
            .map(|record| record.seq)
            .collect();
        assert_eq!(seqs, [0, 1, 2]);
        assert_eq!(second[0].event, stopped("Q3"));
        assert_eq!(sink.next_seq(), 3);
    }

    #[test]
    fn turning_recording_off_keeps_the_numbering_for_later_events() {
        let mut sink = EventSink::default();
        sink.set_recording(true);
        sink.script(stopped("Q1"));
        sink.set_recording(false);
        sink.script(stopped("Q2"));
        sink.set_recording(true);

        sink.script(stopped("Q3"));

        let records = sink.drain_script_events();
        assert_eq!(
            records.iter().map(|r| r.seq).collect::<Vec<_>>(),
            [0, 1],
            "{records:?}"
        );
        assert_eq!(records[1].event, stopped("Q3"));
    }
}
