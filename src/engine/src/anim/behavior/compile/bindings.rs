//! Resolves a node's variable bindings to the class's bindable members.

use super::super::format::{BindingType, RawBinding, RawNode, VariableType};
use super::super::graph::{
    BLENDER_CHILD_MASK_MEMBER, BONE_SWITCH_MASK_MEMBER, InputBinding, Node, NodeKind,
    OutputBinding, members,
};
use super::super::names::ValueSlot;
use super::super::report::Issue;
use super::scope::{GraphScope, PropertyLookup};

/// The variable or character property a binding reads; `None` when it cannot be used (an unknown
/// property was already reported where the file declared it).
fn source(
    scope: &GraphScope<'_>,
    binding: &RawBinding,
    issues: &mut Vec<Issue>,
) -> Option<(ValueSlot, VariableType)> {
    let unknown = |kind: &'static str, count: usize| Issue::UnknownBindingSource {
        member: binding.member_path.clone(),
        kind,
        index: binding.variable_index,
        count,
    };
    match binding.binding_type {
        BindingType::Variable => {
            let found = scope.variable(binding.variable_index);
            if found.is_none() {
                issues.push(unknown("variable", scope.variables.len()));
            }
            found.map(|(id, ty)| (ValueSlot::Variable(id), ty))
        }
        BindingType::CharacterProperty => match scope.property(binding.variable_index) {
            PropertyLookup::OutOfRange => {
                issues.push(unknown("character property", scope.properties.len()));
                None
            }
            PropertyLookup::Undefined => None,
            PropertyLookup::Found(id, ty) => Some((ValueSlot::Property(id), ty)),
        },
    }
}

fn mask_member(kind: &NodeKind) -> Option<&'static str> {
    match kind {
        NodeKind::BlenderChild(_) => Some(BLENDER_CHILD_MASK_MEMBER),
        NodeKind::BoneSwitchChild(_) => Some(BONE_SWITCH_MASK_MEMBER),
        _ => None,
    }
}

/// Fills `node.inputs`, `node.outputs` and a bone weight pointer binding. Output members take
/// precedence: the schema does not say a binding's direction, so the class decides it.
pub(super) fn compile_bindings(
    scope: &GraphScope<'_>,
    raw: &RawNode,
    node: &mut Node,
    issues: &mut Vec<Issue>,
) {
    let (inputs, outputs) = members(&node.kind);
    let mask_member = mask_member(&node.kind);
    for binding in &raw.bindings {
        let member = binding.member_path.as_str();
        if binding.bit_index != -1 {
            issues.push(Issue::UnsupportedBinding {
                member: format!("{member} bit {}", binding.bit_index),
            });
            continue;
        }
        let Some((slot, ty)) = source(scope, binding, issues) else {
            continue;
        };
        let type_issue = || Issue::BindingType {
            member: member.to_owned(),
            ty,
        };
        if let Some(output) = outputs.iter().position(|m| *m == member) {
            if ty.is_scalar() {
                node.outputs.push(OutputBinding {
                    output,
                    target: slot,
                });
            } else {
                issues.push(type_issue());
            }
        } else if let Some(param) = inputs.iter().position(|m| *m == member) {
            if ty.is_scalar() {
                node.inputs.push(InputBinding {
                    param,
                    source: slot,
                });
            } else {
                issues.push(type_issue());
            }
        } else if mask_member == Some(member) {
            match (&mut node.kind, ty) {
                (
                    NodeKind::BlenderChild(child) | NodeKind::BoneSwitchChild(child),
                    VariableType::Pointer,
                ) => child.mask_binding = Some(slot),
                _ => issues.push(type_issue()),
            }
        } else {
            issues.push(Issue::UnsupportedBinding {
                member: member.to_owned(),
            });
        }
    }
}
