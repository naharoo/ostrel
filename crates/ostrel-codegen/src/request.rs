//! The `CodeGeneratorRequest` as the plugin reads it.
//!
//! `prost`'s descriptor types declare no `(ostrel.op)` and `prost` keeps no field a message does not
//! declare, so a request decoded into them carries no Ostrel option. The request therefore keeps its
//! files as the bytes `protoc` sent and is read through descriptors that preserve them.

use std::borrow::Cow;

use prost::Message as _;
use prost_reflect::{DynamicMessage, ReflectMessage as _, Value};
use prost_types::compiler::CodeGeneratorRequest;

/// The files one invocation generates stubs for: their names, the parameter of the invocation, and the
/// descriptors of every file of their import closure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    file_to_generate: Vec<String>,
    parameter: String,
    descriptor_set: Vec<u8>,
}

#[derive(Debug, thiserror::Error)]
#[error("the plugin's stdin carries no CodeGeneratorRequest")]
pub struct RequestUndecodable(#[source] prost::DecodeError);

impl Request {
    /// The request `protoc` or `buf` encoded.
    ///
    /// # Errors
    ///
    /// Returns [`RequestUndecodable`] when the bytes are no `CodeGeneratorRequest`.
    pub fn decode(request: &[u8]) -> Result<Self, RequestUndecodable> {
        let faithful =
            DynamicMessage::decode(CodeGeneratorRequest::default().descriptor(), request)
                .map_err(RequestUndecodable)?;
        let named: CodeGeneratorRequest = faithful.transcode_to().map_err(RequestUndecodable)?;
        Ok(Self {
            file_to_generate: named.file_to_generate,
            parameter: named.parameter.unwrap_or_default(),
            descriptor_set: descriptor_set_of(&faithful),
        })
    }

    /// The request a build script makes: the files to generate, the parameter a `protoc` invocation
    /// would carry, and the encoded `google.protobuf.FileDescriptorSet` of their import closure.
    pub fn of(file_to_generate: Vec<String>, parameter: String, descriptor_set: &[u8]) -> Self {
        Self {
            file_to_generate,
            parameter,
            descriptor_set: descriptor_set.to_vec(),
        }
    }

    pub fn file_to_generate(&self) -> &[String] {
        &self.file_to_generate
    }

    pub fn parameter(&self) -> &str {
        &self.parameter
    }

    /// The encoded `google.protobuf.FileDescriptorSet` of the closure, with every option it carries.
    pub fn descriptor_set(&self) -> &[u8] {
        &self.descriptor_set
    }
}

/// The request's files as one encoded `FileDescriptorSet`, with the options a named decoding drops.
fn descriptor_set_of(request: &DynamicMessage) -> Vec<u8> {
    let files = request
        .get_field_by_name("proto_file")
        .map_or_else(|| Value::List(Vec::new()), Cow::into_owned);
    let mut descriptor_set =
        DynamicMessage::new(prost_types::FileDescriptorSet::default().descriptor());
    descriptor_set.set_field_by_name("file", files);
    descriptor_set.encode_to_vec()
}

#[cfg(test)]
#[path = "request_test.rs"]
mod request_test;
