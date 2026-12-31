//! The payloads the graph's events carry, which the runtime does not deliver: it raises bare
//! events. Counted per event name, so that each kind can be reported once.

use std::collections::BTreeMap;

use serde_json::Value as JsonValue;

use super::super::format::BehaviorFile;
use super::super::graph::DroppedPayload;

/// Every event of a compiled behavior that carries a payload, by event name.
#[derive(Debug, Default)]
pub(super) struct PayloadTally {
    by_event: BTreeMap<String, DroppedPayload>,
}

impl PayloadTally {
    /// Counts the payloads of every event `file`'s nodes name: each `{ "id", "payload" }` object
    /// in their fields whose payload is not null. An event id outside the file's events is left
    /// to the node's own compile, which reports it.
    pub fn add_file(&mut self, file: &BehaviorFile) {
        for node in &file.nodes {
            if let Some(fields) = &node.fields {
                self.add_events_in(fields, &file.events);
            }
        }
    }

    fn add_events_in(&mut self, value: &JsonValue, events: &[String]) {
        match value {
            JsonValue::Object(members) => {
                if let (Some(id), Some(JsonValue::String(payload))) =
                    (members.get("id"), members.get("payload"))
                    && !payload.is_empty()
                {
                    let event = id
                        .as_u64()
                        .and_then(|id| usize::try_from(id).ok())
                        .and_then(|id| events.get(id));
                    if let Some(event) = event {
                        self.count(event, payload);
                    }
                }
                for member in members.values() {
                    self.add_events_in(member, events);
                }
            }
            JsonValue::Array(items) => {
                for item in items {
                    self.add_events_in(item, events);
                }
            }
            _ => {}
        }
    }

    fn count(&mut self, event: &str, payload: &str) {
        self.by_event
            .entry(event.to_owned())
            .or_insert_with(|| DroppedPayload {
                event: event.to_owned(),
                count: 0,
                example: payload.to_owned(),
            })
            .count += 1;
    }

    /// One entry per event name, in name order.
    pub fn finish(self) -> Vec<DroppedPayload> {
        self.by_event.into_values().collect()
    }
}
