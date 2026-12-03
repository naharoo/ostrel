//! The conformance suite: the executable specification every Backend adapter must pass, with the fixture and
//! fault injection its tests use.

mod every_method;
mod factory;
mod faults;
mod faulty_backend;
mod fixture;
mod meta;
#[cfg(test)]
mod recording_backend;

#[cfg(test)]
#[path = "mod_test.rs"]
mod mod_test;
