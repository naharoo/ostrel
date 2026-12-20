use std::collections::BTreeMap;

use ostrel_gateway_proto::identifiers::OpId;
use prost_reflect::{EnumDescriptor, Kind, MessageDescriptor};

use super::ContractDescriptors;

/// The messages and enums reachable from some ops, by full name. Map entry messages are not listed; their
/// value types are.
#[derive(Debug, Default)]
pub(super) struct ReachableTypes {
    pub(super) messages: BTreeMap<String, MessageDescriptor>,
    pub(super) enums: BTreeMap<String, EnumDescriptor>,
}

/// The types reachable from the requests, responses and declared errors of `roots`, and from those types'
/// fields. A declared error name reaches the type of that full name and the type of that name relative to
/// the contract's package, whichever exist.
pub(super) fn reachable_types(contract: &ContractDescriptors, roots: &[OpId]) -> ReachableTypes {
    let pool = contract.pool();
    let package = contract.package().as_str();
    let mut pending: Vec<MessageDescriptor> = Vec::new();
    for op in roots.iter().filter_map(|op| contract.op(op)) {
        let error_names = op.declared_errors.iter().flat_map(|name| {
            let name = name.trim_start_matches('.');
            [name.to_owned(), format!("{package}.{name}")]
        });
        let names = [op.request.clone(), op.response.clone()]
            .into_iter()
            .chain(error_names);
        pending.extend(names.filter_map(|name| pool.get_message_by_name(&name)));
    }

    let mut reachable = ReachableTypes::default();
    while let Some(message) = pending.pop() {
        if reachable.messages.contains_key(message.full_name()) {
            continue;
        }
        for field in message.fields() {
            let kind = field.kind();
            let kind = match kind.as_message().filter(|_| field.is_map()) {
                Some(entry) => entry.map_entry_value_field().kind(),
                None => kind,
            };
            if let Kind::Message(field_message) = kind {
                pending.push(field_message);
            } else if let Kind::Enum(enumeration) = kind {
                reachable
                    .enums
                    .insert(enumeration.full_name().to_owned(), enumeration);
            }
        }
        reachable
            .messages
            .insert(message.full_name().to_owned(), message);
    }
    reachable
}

#[cfg(test)]
#[path = "reachability_test.rs"]
mod reachability_test;
