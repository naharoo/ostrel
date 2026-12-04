//! The use cases a node runs for a responder's Session: what it registers, the credits it grants, the
//! invocations it claims and the results it reports back.

pub mod completion;
pub mod credits;
pub mod detail;
pub mod registration;
pub mod responder_contract;
pub mod result;
pub mod serve_rule;
pub mod session_token;
pub mod settings;

#[cfg(test)]
#[path = "mod_test.rs"]
mod mod_test;
