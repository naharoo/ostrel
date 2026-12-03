//! The contract push and check pipeline.

mod breaking;
mod expressions;
mod linked;
mod naming;
mod ownership;
mod report;

#[cfg(test)]
pub(crate) mod test_support;

#[cfg(test)]
#[path = "mod_test.rs"]
mod mod_test;
