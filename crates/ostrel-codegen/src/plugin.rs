//! The plugin protocol: one `CodeGeneratorRequest` in, one `CodeGeneratorResponse` out.
//!
//! `protoc` reads the response from the plugin's stdout, so the bytes [`run`] writes are the only bytes
//! that may ever go there: anything else makes the response unreadable. A contract the plugin cannot
//! generate is reported in the response's `error` field, which `protoc` prints and which leaves the
//! exit status zero; only a request that does not decode at all is an error of the process itself.

use std::io::{Read, Write};

use prost::Message as _;
use prost_types::compiler::CodeGeneratorResponse;
use prost_types::compiler::code_generator_response::Feature;

use crate::contract::Contract;
use crate::parameters::{ParameterError, RustStubParameters};
use crate::request::{Request, RequestUndecodable};
use crate::rust;

#[derive(Debug, thiserror::Error)]
pub enum PluginError {
    #[error(transparent)]
    Request(#[from] RequestUndecodable),
    #[error("the plugin could not read its request")]
    Read(#[source] std::io::Error),
    #[error("the plugin could not write its response")]
    Write(#[source] std::io::Error),
}

/// Reads the request from `request` and writes the response to `response`, which for the `protoc`
/// plugin is stdin and stdout.
///
/// # Errors
///
/// Returns [`PluginError`] when the request cannot be read or does not decode, or when the response
/// cannot be written. Nothing is written in the first two cases, so a caller reports the error on
/// stderr and exits non-zero, as `protoc` expects.
pub fn run(request: &mut impl Read, response: &mut impl Write) -> Result<(), PluginError> {
    let mut requested = Vec::new();
    request
        .read_to_end(&mut requested)
        .map_err(PluginError::Read)?;
    let answer = respond(&requested)?;
    response.write_all(&answer).map_err(PluginError::Write)?;
    response.flush().map_err(PluginError::Write)
}

/// The bytes of the one `CodeGeneratorResponse` that answers `request`.
///
/// # Errors
///
/// Returns [`RequestUndecodable`] when `request` is no `CodeGeneratorRequest`. Everything else the
/// plugin can fail at is carried in the response.
pub fn respond(request: &[u8]) -> Result<Vec<u8>, RequestUndecodable> {
    Ok(response_of(&Request::decode(request)?).encode_to_vec())
}

fn response_of(request: &Request) -> CodeGeneratorResponse {
    let supported_features = Some(Feature::Proto3Optional as u64);
    match generated(request) {
        Ok(file) => CodeGeneratorResponse {
            error: None,
            supported_features,
            file,
        },
        Err(error) => CodeGeneratorResponse {
            error: Some(error),
            supported_features,
            file: Vec::new(),
        },
    }
}

/// The files of the request, or why the plugin writes none of them, as `protoc` prints it.
fn generated(
    request: &Request,
) -> Result<Vec<prost_types::compiler::code_generator_response::File>, String> {
    let parameters: RustStubParameters = request
        .parameter()
        .parse()
        .map_err(|error: ParameterError| error.to_string())?;
    let contract = Contract::of_request(request).map_err(|error| error.to_string())?;
    let files = rust::generate(&contract, &parameters).map_err(|error| error.to_string())?;
    Ok(files
        .iter()
        .map(
            |file| prost_types::compiler::code_generator_response::File {
                name: Some(file.name().to_owned()),
                content: Some(file.content().to_owned()),
                insertion_point: None,
                generated_code_info: None,
            },
        )
        .collect())
}

#[cfg(test)]
#[path = "plugin_test.rs"]
mod plugin_test;
