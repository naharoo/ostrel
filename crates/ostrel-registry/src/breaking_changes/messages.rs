use prost_reflect::{FieldDescriptor, MessageDescriptor};

use super::{
    BreakingChange, BreakingChangeKind, ElementPath, FieldCardinality, FieldType, OneofMembership,
};

/// The breaking changes of a reachable message: its deletion, or the changes of its fields in declaration
/// order, then the fields of the new message that reuse a number reserved in the old one.
pub(super) fn message_changes(
    old: &MessageDescriptor,
    new: Option<&MessageDescriptor>,
) -> Vec<BreakingChange> {
    let Some(new) = new else {
        return vec![BreakingChange {
            path: ElementPath::message(old),
            kind: BreakingChangeKind::MessageDeleted,
        }];
    };
    let mut changes = Vec::new();
    for old_field in fields_in_declaration_order(old) {
        match new.get_field(old_field.number()) {
            Some(new_field) => changes.extend(field_changes(&old_field, &new_field)),
            None if is_reserved(new, &old_field) => {}
            None => changes.push(BreakingChange {
                path: ElementPath::field(&old_field),
                kind: BreakingChangeKind::FieldDeleted {
                    number: old_field.number(),
                },
            }),
        }
    }
    changes.extend(
        fields_in_declaration_order(new)
            .into_iter()
            .filter(|new_field| {
                old.reserved_ranges()
                    .any(|range| range.contains(&new_field.number()))
            })
            .map(|new_field| BreakingChange {
                path: ElementPath::field(&new_field),
                kind: BreakingChangeKind::FieldNumberReused {
                    number: new_field.number(),
                },
            }),
    );
    changes
}

fn fields_in_declaration_order(message: &MessageDescriptor) -> Vec<FieldDescriptor> {
    let mut fields: Vec<FieldDescriptor> = message.fields().collect();
    fields.sort_by_key(|field| field.path().last().copied());
    fields
}

/// Whether `message` reserves the number or the name of `field`; either one makes deleting the field
/// compatible.
fn is_reserved(message: &MessageDescriptor, field: &FieldDescriptor) -> bool {
    message
        .reserved_ranges()
        .any(|range| range.contains(&field.number()))
        || message.reserved_names().any(|name| name == field.name())
}

fn field_changes(old: &FieldDescriptor, new: &FieldDescriptor) -> Vec<BreakingChange> {
    let mut kinds = Vec::new();
    if old.name() != new.name() || old.json_name() != new.json_name() {
        kinds.push(BreakingChangeKind::FieldNameChanged {
            old_name: old.name().to_owned(),
            old_json_name: old.json_name().to_owned(),
            new_name: new.name().to_owned(),
            new_json_name: new.json_name().to_owned(),
        });
    }
    let (old_type, new_type) = (FieldType::of(old), FieldType::of(new));
    if old_type != new_type {
        kinds.push(BreakingChangeKind::FieldTypeChanged {
            old: old_type,
            new: new_type,
        });
    }
    let (old_cardinality, new_cardinality) = (FieldCardinality::of(old), FieldCardinality::of(new));
    if old_cardinality != new_cardinality {
        kinds.push(BreakingChangeKind::FieldCardinalityChanged {
            old: old_cardinality,
            new: new_cardinality,
        });
    }
    let (old_oneof, new_oneof) = (OneofMembership::of(old), OneofMembership::of(new));
    if old_oneof != new_oneof {
        kinds.push(BreakingChangeKind::FieldOneofChanged {
            old: old_oneof,
            new: new_oneof,
        });
    }
    kinds
        .into_iter()
        .map(|kind| BreakingChange {
            path: ElementPath::field(new),
            kind,
        })
        .collect()
}

#[cfg(test)]
#[path = "messages_test.rs"]
mod messages_test;
