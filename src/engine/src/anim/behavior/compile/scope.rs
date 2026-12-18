//! Maps one graph file's local indices (nodes, events, variables, character properties) to global ids.

use std::collections::HashMap;

use super::super::expr::Identifier;
use super::super::format::{BehaviorFile, RawEvent, VariableType};
use super::super::graph::NodeId;
use super::super::names::{EventId, MaskId, PropertyId, ValueSlot, VariableId};
use super::super::report::Issue;

/// A binding's character property index, resolved.
pub(super) enum PropertyLookup {
    OutOfRange,
    /// Declared by the graph but not by the character; reported where the graph declared it.
    Undefined,
    Found(PropertyId, VariableType),
}

pub(super) struct GraphScope<'f> {
    pub file: &'f BehaviorFile,
    pub graph: usize,
    pub base: u32,
    pub events: Vec<EventId>,
    pub variables: Vec<(VariableId, VariableType)>,
    /// `None` for a property the character does not define (reported when declared).
    pub properties: Vec<Option<(PropertyId, VariableType)>>,
    /// Masks of this file's `hkbBoneWeightArray` nodes, by local node id.
    pub masks: HashMap<i32, MaskId>,
}

impl<'f> GraphScope<'f> {
    pub fn new(file: &'f BehaviorFile, graph: usize, base: u32) -> Self {
        Self {
            file,
            graph,
            base,
            events: Vec::new(),
            variables: Vec::new(),
            properties: Vec::new(),
            masks: HashMap::new(),
        }
    }

    /// Global id of a local node id known to be in range.
    pub fn global(&self, local: i32) -> NodeId {
        NodeId(self.base + local as u32)
    }

    /// Global id of a node reference read from a file; an out-of-range id is an issue.
    pub fn node(&self, local: Option<i32>, issues: &mut Vec<Issue>) -> Option<NodeId> {
        let local = local?;
        let count = self.file.nodes.len();
        if usize::try_from(local).is_ok_and(|index| index < count) {
            Some(self.global(local))
        } else {
            issues.push(Issue::DanglingNode { id: local, count });
            None
        }
    }

    pub fn nodes(&self, locals: &[i32], issues: &mut Vec<Issue>) -> Vec<NodeId> {
        locals
            .iter()
            .filter_map(|&local| self.node(Some(local), issues))
            .collect()
    }

    /// Global id of a local event id; `-1` is no event.
    pub fn event(&self, local: i32, issues: &mut Vec<Issue>) -> Option<EventId> {
        if local == -1 {
            return None;
        }
        let event = usize::try_from(local)
            .ok()
            .and_then(|index| self.events.get(index).copied());
        if event.is_none() {
            issues.push(Issue::UnknownEvent {
                id: local,
                count: self.events.len(),
            });
        }
        event
    }

    pub fn raw_event(&self, raw: Option<&RawEvent>, issues: &mut Vec<Issue>) -> Option<EventId> {
        raw.and_then(|raw| self.event(raw.id, issues))
    }

    pub fn variable(&self, index: i32) -> Option<(VariableId, VariableType)> {
        usize::try_from(index)
            .ok()
            .and_then(|index| self.variables.get(index).copied())
    }

    pub fn property(&self, index: i32) -> PropertyLookup {
        match usize::try_from(index)
            .ok()
            .and_then(|index| self.properties.get(index))
        {
            None => PropertyLookup::OutOfRange,
            Some(None) => PropertyLookup::Undefined,
            Some(Some((id, ty))) => PropertyLookup::Found(*id, *ty),
        }
    }

    /// Resolves an expression identifier against this file's variables, events and character
    /// properties, exactly first and then ignoring case.
    pub fn identifier(&self, name: &str) -> Option<Identifier> {
        self.identifier_matching(|candidate| candidate == name)
            .or_else(|| self.identifier_matching(|candidate| candidate.eq_ignore_ascii_case(name)))
    }

    fn identifier_matching(&self, matches: impl Fn(&str) -> bool) -> Option<Identifier> {
        let file = self.file;
        if let Some(index) = file.variables.iter().position(|v| matches(&v.name)) {
            let (id, ty) = self.variables[index];
            return Some(Identifier::Value(ValueSlot::Variable(id), ty));
        }
        if let Some(index) = file.events.iter().position(|e| matches(e)) {
            return Some(Identifier::Event(self.events[index]));
        }
        let index = file
            .character_properties
            .iter()
            .position(|p| matches(&p.name))?;
        let (id, ty) = self.properties[index]?;
        Some(Identifier::Value(ValueSlot::Property(id), ty))
    }
}
