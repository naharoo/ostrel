//! The canonical form of a contract's descriptor set and its content hash. The registry and the codegen plugin both
//! go through [`canonicalize`], so a hash embedded by generated code compares equal to the registry's.

mod content_hash;
mod json_name;

use prost::Message as _;
use prost_reflect::{DynamicMessage, ReflectMessage as _, Value};

pub use crate::literals::ContentHashLiteral;
pub use content_hash::{ContentHash, ContentHashError};
use json_name::default_json_name;

/// An encoded `google.protobuf.FileDescriptorSet` in canonical form, with its content hash. Only [`canonicalize`]
/// creates one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanonicalDescriptorSet {
    encoded: Vec<u8>,
    content_hash: ContentHash,
}

impl CanonicalDescriptorSet {
    pub fn as_bytes(&self) -> &[u8] {
        &self.encoded
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.encoded
    }

    pub fn content_hash(&self) -> &ContentHash {
        &self.content_hash
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum CanonicalizeError {
    #[error("descriptor set does not decode as a google.protobuf.FileDescriptorSet")]
    Decode(#[source] prost::DecodeError),
    #[error("descriptor set contains no files")]
    NoFiles,
    #[error("file {index} of the descriptor set has no name")]
    UnnamedFile { index: usize },
    #[error("file {name:?} appears more than once in the descriptor set")]
    DuplicateFile { name: String },
    #[error("a field in file {file:?} has neither a name nor a json_name")]
    UnnamedField { file: String },
}

/// Brings an encoded `FileDescriptorSet` into canonical form: source info removed from every file, `json_name`
/// computed for every field and extension that has none, files sorted by name in byte order, and the result
/// encoded with known fields in field-number order. Messages, fields, enum values and every other repeated element
/// keep their declaration order. Options, including custom options such as `(ostrel.op)`, and fields unknown to
/// `descriptor.proto` are kept, so two sets that differ in them never share a content hash.
///
/// The set is canonicalised as it is; whether its files link is not checked here.
pub fn canonicalize(
    encoded_descriptor_set: &[u8],
) -> Result<CanonicalDescriptorSet, CanonicalizeError> {
    let mut descriptor_set = DynamicMessage::decode(
        prost_types::FileDescriptorSet::default().descriptor(),
        encoded_descriptor_set,
    )
    .map_err(CanonicalizeError::Decode)?;
    let Some(Value::List(files)) = descriptor_set.take_field_by_name("file") else {
        return Err(CanonicalizeError::NoFiles);
    };
    let canonical_files = canonical_files(files)?;
    descriptor_set.set_field_by_name("file", Value::List(canonical_files));

    let encoded = descriptor_set.encode_to_vec();
    let content_hash = ContentHash::of_canonical_bytes(&encoded);
    Ok(CanonicalDescriptorSet {
        encoded,
        content_hash,
    })
}

fn canonical_files(files: Vec<Value>) -> Result<Vec<Value>, CanonicalizeError> {
    let mut named_files = files
        .into_iter()
        .enumerate()
        .map(|(index, file)| match file_name(&file) {
            Some(name) => Ok((name, file)),
            None => Err(CanonicalizeError::UnnamedFile { index }),
        })
        .collect::<Result<Vec<_>, _>>()?;
    named_files.sort_by(|(first, _), (second, _)| first.cmp(second));
    if let Some(name) = first_duplicate_name(&named_files) {
        return Err(CanonicalizeError::DuplicateFile { name });
    }
    named_files
        .into_iter()
        .map(|(name, mut file)| {
            if let Some(file) = file.as_message_mut() {
                file.clear_field_by_name("source_code_info");
                populate_file_json_names(file, &name)?;
            }
            Ok(file)
        })
        .collect()
}

fn file_name(file: &Value) -> Option<String> {
    let name = file.as_message()?.get_field_by_name("name")?;
    name.as_str()
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
}

fn first_duplicate_name(named_files_sorted_by_name: &[(String, Value)]) -> Option<String> {
    named_files_sorted_by_name
        .windows(2)
        .find_map(|pair| match pair {
            [(first, _), (second, _)] if first == second => Some(first.clone()),
            _ => None,
        })
}

fn populate_file_json_names(
    file: &mut DynamicMessage,
    file_name: &str,
) -> Result<(), CanonicalizeError> {
    for extension in repeated_messages_mut(file, "extension") {
        populate_json_name(extension, file_name)?;
    }
    for message in repeated_messages_mut(file, "message_type") {
        populate_message_json_names(message, file_name)?;
    }
    Ok(())
}

fn populate_message_json_names(
    message: &mut DynamicMessage,
    file_name: &str,
) -> Result<(), CanonicalizeError> {
    for field in repeated_messages_mut(message, "field") {
        populate_json_name(field, file_name)?;
    }
    for extension in repeated_messages_mut(message, "extension") {
        populate_json_name(extension, file_name)?;
    }
    for nested in repeated_messages_mut(message, "nested_type") {
        populate_message_json_names(nested, file_name)?;
    }
    Ok(())
}

fn populate_json_name(
    field: &mut DynamicMessage,
    file_name: &str,
) -> Result<(), CanonicalizeError> {
    if field.has_field_by_name("json_name") {
        return Ok(());
    }
    let json_name = field
        .get_field_by_name("name")
        .and_then(|name| {
            name.as_str()
                .filter(|name| !name.is_empty())
                .map(default_json_name)
        })
        .ok_or_else(|| CanonicalizeError::UnnamedField {
            file: file_name.to_owned(),
        })?;
    field.set_field_by_name("json_name", Value::String(json_name));
    Ok(())
}

fn repeated_messages_mut<'a>(
    message: &'a mut DynamicMessage,
    field_name: &str,
) -> impl Iterator<Item = &'a mut DynamicMessage> {
    message
        .get_field_by_name_mut(field_name)
        .and_then(Value::as_list_mut)
        .into_iter()
        .flatten()
        .filter_map(Value::as_message_mut)
}

#[cfg(test)]
#[path = "mod_test.rs"]
mod mod_test;
