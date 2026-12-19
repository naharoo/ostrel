//! `protoc-gen-ostrel`: the generator that writes a contract's stubs — a typed client per service, the
//! handler trait a responder implements with its dispatch and reply of every op, the declared-error
//! union of every op, the op constants and the canonical descriptor set — from a `CodeGeneratorRequest`
//! of `protoc` or `buf`.
//!
//! [`plugin::respond`] is the whole plugin: bytes of a request in, bytes of one `CodeGeneratorResponse`
//! out. Nothing else may ever reach stdout, so no part of this crate prints.

mod base64;
pub mod contract;
pub mod generated;
pub mod java;
mod keywords;
mod naming;
pub mod parameters;
pub mod plugin;
pub mod python;
pub mod request;
pub mod rust;
#[cfg(feature = "prost-build")]
pub mod service_generator;
mod source;
pub mod ts;

pub use naming::NameError;

#[cfg(test)]
mod test_support;
