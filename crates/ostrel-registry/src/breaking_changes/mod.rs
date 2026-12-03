//! The breaking-change check between two revisions of a contract, and the compatibility of a responder's
//! contract with the latest revision.

mod change;
mod contract;
mod element_path;
mod enums;
mod field_type;
mod messages;
mod reachability;
mod responder;
mod rule;
mod services;

#[cfg(test)]
mod test_support;

#[cfg(test)]
#[path = "mod_test.rs"]
mod mod_test;
