//! What a caller sees of the public error enums from outside the crate: each is matched with a wildcard arm that
//! the compiler accepts only because the enum is non-exhaustive, so that a variant added later is not a breaking
//! release of a published crate.
#![deny(unreachable_patterns)]

use ostrel_gateway_proto::canonical_descriptor_set::{
    CanonicalizeError as Canonicalize, ContentHashError,
};
use ostrel_gateway_proto::identifiers::{
    AttemptNumberError, ContractPackageError, GroupNameError, IdError, OpIdError,
};

#[test]
fn id_error_is_matched_with_a_wildcard_arm() {
    fn read(value: Option<&IdError>) -> u8 {
        match value {
            None => 0,
            Some(
                IdError::Empty
                | IdError::ContainsWhitespace
                | IdError::WrongPrefix { .. }
                | IdError::MalformedUuid
                | IdError::WrongUuidVersion { .. }
                | IdError::WrongUuidVariant,
            ) => 1,
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn attempt_number_error_is_matched_with_a_wildcard_arm() {
    fn read(value: Option<&AttemptNumberError>) -> u8 {
        match value {
            None => 0,
            Some(AttemptNumberError::Zero) => 1,
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn contract_package_error_is_matched_with_a_wildcard_arm() {
    fn read(value: Option<&ContractPackageError>) -> u8 {
        match value {
            None => 0,
            Some(
                ContractPackageError::Empty
                | ContractPackageError::InvalidSegment { .. }
                | ContractPackageError::MissingMajorVersion { .. },
            ) => 1,
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn op_id_error_is_matched_with_a_wildcard_arm() {
    fn read(value: Option<&OpIdError>) -> u8 {
        match value {
            None => 0,
            Some(
                OpIdError::Empty
                | OpIdError::MissingMethodSeparator
                | OpIdError::MissingMethod
                | OpIdError::MissingService
                | OpIdError::MissingPackage
                | OpIdError::InvalidService { .. }
                | OpIdError::InvalidMethod { .. }
                | OpIdError::InvalidPackage(..),
            ) => 1,
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn group_name_error_is_matched_with_a_wildcard_arm() {
    fn read(value: Option<&GroupNameError>) -> u8 {
        match value {
            None => 0,
            Some(
                GroupNameError::Empty
                | GroupNameError::TooLong { .. }
                | GroupNameError::InvalidFirstCharacter { .. }
                | GroupNameError::InvalidCharacter { .. },
            ) => 1,
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn canonicalize_error_is_matched_with_a_wildcard_arm() {
    fn read(value: Option<&Canonicalize>) -> u8 {
        match value {
            None => 0,
            Some(
                Canonicalize::Decode(..)
                | Canonicalize::NoFiles
                | Canonicalize::UnnamedFile { .. }
                | Canonicalize::DuplicateFile { .. }
                | Canonicalize::UnnamedField { .. },
            ) => 1,
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn content_hash_error_is_matched_with_a_wildcard_arm() {
    fn read(value: Option<&ContentHashError>) -> u8 {
        match value {
            None => 0,
            Some(
                ContentHashError::MissingAlgorithmPrefix
                | ContentHashError::WrongDigestLength { .. }
                | ContentHashError::InvalidDigestCharacter { .. },
            ) => 1,
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}
