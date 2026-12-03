use prost_reflect::{EnumDescriptor, EnumValueDescriptor};

use super::{BreakingChange, BreakingChangeKind};
use crate::contract_descriptor::ElementPath;

/// The breaking changes of a reachable enum: its deletion, or the changes of its values in declaration
/// order.
pub(super) fn enum_changes(
    old: &EnumDescriptor,
    new: Option<&EnumDescriptor>,
) -> Vec<BreakingChange> {
    let Some(new) = new else {
        return vec![BreakingChange {
            path: ElementPath::enumeration(old),
            kind: BreakingChangeKind::EnumDeleted,
        }];
    };
    old.values()
        .filter_map(|old_value| value_change(&old_value, new))
        .collect()
}

fn value_change(old_value: &EnumValueDescriptor, new: &EnumDescriptor) -> Option<BreakingChange> {
    let number = old_value.number();
    let kept = new
        .get_value_by_name(old_value.name())
        .is_some_and(|new_value| new_value.number() == number);
    if kept {
        return None;
    }
    if let Some(new_value) = new.get_value(number) {
        return Some(BreakingChange {
            path: ElementPath::enum_value(&new_value),
            kind: BreakingChangeKind::EnumValueChanged {
                number,
                old_name: old_value.name().to_owned(),
                new_name: new_value.name().to_owned(),
            },
        });
    }
    (!reserves_number_and_name(new, old_value)).then(|| BreakingChange {
        path: ElementPath::enum_value(old_value),
        kind: BreakingChangeKind::EnumValueDeleted { number },
    })
}

/// Deleting a value is compatible only when both its number and its name are reserved.
fn reserves_number_and_name(enumeration: &EnumDescriptor, value: &EnumValueDescriptor) -> bool {
    enumeration
        .reserved_ranges()
        .any(|range| range.contains(&value.number()))
        && enumeration
            .reserved_names()
            .any(|name| name == value.name())
}

#[cfg(test)]
#[path = "enums_test.rs"]
mod enums_test;
