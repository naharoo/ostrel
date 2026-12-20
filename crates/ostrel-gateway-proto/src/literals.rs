//! Op ids and content hashes written as literals in source, checked while the program is built.
//!
//! A literal that is not valid fails the build where it is written, so the value a macro yields needs no
//! `Result`: `op_id!` and `content_hash!` evaluate the check in an inline `const` block.

/// A text that is an op id, as `OpId::from_str` accepts it, split into its parts. Only [`OpIdLiteral::of`]
/// makes one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpIdLiteral<'text> {
    pub(crate) package: &'text str,
    pub(crate) service: &'text str,
    pub(crate) method: &'text str,
}

/// A text that is a content hash, as `ContentHash::from_str` accepts it. Only [`ContentHashLiteral::of`]
/// makes one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContentHashLiteral<'text> {
    pub(crate) text: &'text str,
}

const HASH_PREFIX: &[u8] = b"sha256:";
const DIGEST_LENGTH: usize = 64;

impl<'text> OpIdLiteral<'text> {
    /// The parts of `text`, or `None` where `OpId::from_str` refuses it.
    #[must_use]
    pub const fn of(text: &'text str) -> Option<Self> {
        let bytes = text.as_bytes();
        let Some(slash) = first_index_of(bytes, b'/') else {
            return None;
        };
        let Some((qualified_service, method_with_slash)) = text.split_at_checked(slash) else {
            return None;
        };
        let Some((_, method)) = method_with_slash.split_at_checked(1) else {
            return None;
        };
        let Some(dot) = last_index_of(qualified_service.as_bytes(), b'.') else {
            return None;
        };
        let Some((package, dot_service)) = qualified_service.split_at_checked(dot) else {
            return None;
        };
        let Some((_, service)) = dot_service.split_at_checked(1) else {
            return None;
        };
        if !is_identifier(method.as_bytes())
            || !is_identifier(service.as_bytes())
            || !is_contract_package(package.as_bytes())
        {
            return None;
        }
        Some(Self {
            package,
            service,
            method,
        })
    }
}

impl<'text> ContentHashLiteral<'text> {
    /// `text` itself, or `None` where `ContentHash::from_str` refuses it.
    #[must_use]
    pub const fn of(text: &'text str) -> Option<Self> {
        let Some(digest) = strip_prefix(text.as_bytes(), HASH_PREFIX) else {
            return None;
        };
        if digest.len() != DIGEST_LENGTH || !is_lowercase_hex(digest) {
            return None;
        }
        Some(Self { text })
    }
}

/// An `OpId` for a literal text; a text that is no op id fails the build.
///
/// ```
/// let op = ostrel_gateway_proto::op_id!("acme.orders.v1.Orders/Create");
/// assert_eq!(op.method(), "Create");
/// ```
///
/// ```compile_fail
/// let _ = ostrel_gateway_proto::op_id!("acme.orders.Orders/Create");
/// ```
#[macro_export]
macro_rules! op_id {
    (literal $text:literal) => {
        const {
            match $crate::identifiers::OpIdLiteral::of($text) {
                Some(literal) => literal,
                None => panic!(concat!("`", $text, "` is not an op id")),
            }
        }
    };
    ($text:literal) => {
        $crate::identifiers::OpId::from($crate::op_id!(literal $text))
    };
}

/// A `ContentHash` for a literal text; a text that is no content hash fails the build.
///
/// ```
/// let hash = ostrel_gateway_proto::content_hash!("sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
/// assert!(hash.as_str().starts_with("sha256:e3b0"));
/// ```
///
/// ```compile_fail
/// let _ = ostrel_gateway_proto::content_hash!("sha256:E3B0");
/// ```
#[macro_export]
macro_rules! content_hash {
    (literal $text:literal) => {
        const {
            match $crate::canonical_descriptor_set::ContentHashLiteral::of($text) {
                Some(literal) => literal,
                None => panic!(concat!("`", $text, "` is not a content hash")),
            }
        }
    };
    ($text:literal) => {
        $crate::canonical_descriptor_set::ContentHash::from($crate::content_hash!(literal $text))
    };
}

const fn first_index_of(bytes: &[u8], wanted: u8) -> Option<usize> {
    let mut rest = bytes;
    let mut index = 0;
    while let Some((byte, tail)) = rest.split_first() {
        if *byte == wanted {
            return Some(index);
        }
        rest = tail;
        index += 1;
    }
    None
}

const fn last_index_of(bytes: &[u8], wanted: u8) -> Option<usize> {
    let mut rest = bytes;
    while let Some((byte, head)) = rest.split_last() {
        if *byte == wanted {
            return Some(head.len());
        }
        rest = head;
    }
    None
}

const fn is_identifier(bytes: &[u8]) -> bool {
    let Some((first, mut rest)) = bytes.split_first() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || *first == b'_') {
        return false;
    }
    while let Some((byte, tail)) = rest.split_first() {
        if !(byte.is_ascii_alphanumeric() || *byte == b'_') {
            return false;
        }
        rest = tail;
    }
    true
}

const fn is_lowercase_hex(bytes: &[u8]) -> bool {
    let mut rest = bytes;
    while let Some((byte, tail)) = rest.split_first() {
        if !(byte.is_ascii_digit() || matches!(*byte, b'a'..=b'f')) {
            return false;
        }
        rest = tail;
    }
    true
}

const fn is_contract_package(bytes: &[u8]) -> bool {
    let mut rest = bytes;
    loop {
        let Some(dot) = first_index_of(rest, b'.') else {
            return is_identifier(rest) && is_major_version(rest);
        };
        let Some((segment, after)) = rest.split_at_checked(dot) else {
            return false;
        };
        let Some((_, tail)) = after.split_first() else {
            return false;
        };
        if !is_identifier(segment) {
            return false;
        }
        rest = tail;
    }
}

const fn is_major_version(segment: &[u8]) -> bool {
    let Some((b'v', numbered)) = segment.split_first() else {
        return false;
    };
    let digits = leading_digits(numbered);
    let Some((major, pre_release)) = numbered.split_at_checked(digits) else {
        return false;
    };
    if !is_positive_number_without_leading_zero(major) {
        return false;
    }
    if pre_release.is_empty() {
        return true;
    }
    match strip_prefix(pre_release, b"alpha") {
        Some(number) => is_positive_number_without_leading_zero(number),
        None => match strip_prefix(pre_release, b"beta") {
            Some(number) => is_positive_number_without_leading_zero(number),
            None => false,
        },
    }
}

const fn strip_prefix<'bytes>(bytes: &'bytes [u8], prefix: &[u8]) -> Option<&'bytes [u8]> {
    let mut rest = bytes;
    let mut wanted = prefix;
    while let Some((expected, wanted_tail)) = wanted.split_first() {
        let Some((byte, tail)) = rest.split_first() else {
            return None;
        };
        if *byte != *expected {
            return None;
        }
        rest = tail;
        wanted = wanted_tail;
    }
    Some(rest)
}

const fn leading_digits(bytes: &[u8]) -> usize {
    let mut rest = bytes;
    let mut count = 0;
    while let Some((byte, tail)) = rest.split_first() {
        if !byte.is_ascii_digit() {
            break;
        }
        rest = tail;
        count += 1;
    }
    count
}

const fn is_positive_number_without_leading_zero(bytes: &[u8]) -> bool {
    let Some((first, _)) = bytes.split_first() else {
        return false;
    };
    matches!(*first, b'1'..=b'9') && leading_digits(bytes) == bytes.len()
}

#[cfg(test)]
#[path = "literals_test.rs"]
mod literals_test;
