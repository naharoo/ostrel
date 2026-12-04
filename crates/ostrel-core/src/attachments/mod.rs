//! The parties waiting on a call and what each of them finally gets.

pub mod attachment;
pub mod lookup;
pub mod waiting;

#[cfg(test)]
#[path = "mod_test.rs"]
mod mod_test;
