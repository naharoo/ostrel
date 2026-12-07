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
        let bytes = text.as_bytes();
        if bytes.len() != HASH_PREFIX.len() + DIGEST_LENGTH {
            return None;
        }
        let mut index = 0;
        while index < bytes.len() {
            let byte = bytes[index];
            let wanted = if index < HASH_PREFIX.len() {
                byte == HASH_PREFIX[index]
            } else {
                byte.is_ascii_digit() || matches!(byte, b'a'..=b'f')
            };
            if !wanted {
                return None;
            }
            index += 1;
        }
        Some(Self { text })
    }
}

/// An `OpId` for a literal text; a text that is no op id fails the build.
///
/// ```
/// let op = ostrel_proto::op_id!("acme.orders.v1.Orders/Create");
/// assert_eq!(op.method(), "Create");
/// ```
///
/// ```compile_fail
/// let _ = ostrel_proto::op_id!("acme.orders.Orders/Create");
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
/// let hash = ostrel_proto::content_hash!("sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
/// assert!(hash.as_str().starts_with("sha256:e3b0"));
/// ```
///
/// ```compile_fail
/// let _ = ostrel_proto::content_hash!("sha256:E3B0");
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
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == wanted {
            return Some(index);
        }
        index += 1;
    }
    None
}

const fn last_index_of(bytes: &[u8], wanted: u8) -> Option<usize> {
    let mut index = bytes.len();
    while index > 0 {
        index -= 1;
        if bytes[index] == wanted {
            return Some(index);
        }
    }
    None
}

const fn is_identifier(bytes: &[u8]) -> bool {
    if bytes.is_empty() || !(bytes[0].is_ascii_alphabetic() || bytes[0] == b'_') {
        return false;
    }
    let mut index = 1;
    while index < bytes.len() {
        if !(bytes[index].is_ascii_alphanumeric() || bytes[index] == b'_') {
            return false;
        }
        index += 1;
    }
    true
}

const fn is_contract_package(bytes: &[u8]) -> bool {
    let mut segment_start = 0;
    let mut index = 0;
    while index <= bytes.len() {
        if index == bytes.len() || bytes[index] == b'.' {
            let (_, rest) = bytes.split_at(segment_start);
            let (segment, _) = rest.split_at(index - segment_start);
            if !is_identifier(segment) {
                return false;
            }
            if index == bytes.len() {
                return is_major_version(segment);
            }
            segment_start = index + 1;
        }
        index += 1;
    }
    false
}

const fn is_major_version(segment: &[u8]) -> bool {
    if segment.is_empty() || segment[0] != b'v' {
        return false;
    }
    let (_, numbered) = segment.split_at(1);
    let digits = leading_digits(numbered);
    let (major, pre_release) = numbered.split_at(digits);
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
    if bytes.len() < prefix.len() {
        return None;
    }
    let (head, tail) = bytes.split_at(prefix.len());
    let mut index = 0;
    while index < prefix.len() {
        if head[index] != prefix[index] {
            return None;
        }
        index += 1;
    }
    Some(tail)
}

const fn leading_digits(bytes: &[u8]) -> usize {
    let mut count = 0;
    while count < bytes.len() && bytes[count].is_ascii_digit() {
        count += 1;
    }
    count
}

const fn is_positive_number_without_leading_zero(bytes: &[u8]) -> bool {
    if bytes.is_empty() || !matches!(bytes[0], b'1'..=b'9') {
        return false;
    }
    leading_digits(bytes) == bytes.len()
}

#[cfg(test)]
#[path = "literals_test.rs"]
mod literals_test;
