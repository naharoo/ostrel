//! Schema validation of request, response and stream item payloads.

mod constraints;
mod rules;

#[cfg(test)]
pub(crate) mod test_support;

#[cfg(test)]
#[path = "mod_test.rs"]
mod mod_test;
