use std::fmt;
use std::marker::PhantomData;
use std::str::FromStr;

use uuid::{Uuid, Variant};

/// An identifier whose text form is a kind prefix followed by a lowercase, hyphenated version 7 UUID,
/// e.g. `c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f`.
///
/// Only that canonical text form is accepted, so equal identifiers always have equal text. Identifiers order by
/// the UUID, which for version 7 is creation time first.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PrefixedId<K> {
    uuid: Uuid,
    kind: PhantomData<K>,
}

/// The kind of a [`PrefixedId`]: its text prefix and its type name. Only Ostrel's own crates define kinds.
pub trait IdKind: sealed::Sealed {
    const PREFIX: &'static str;
    const TYPE_NAME: &'static str;
}

/// What keeps a kind of identifier a matter of Ostrel's own crates: not part of the API, and not covered by its
/// versioning.
#[doc(hidden)]
pub mod sealed {
    pub trait Sealed {}
}

macro_rules! id_kind {
    ($kind:ident, $alias:ident, $prefix:literal, $doc:literal) => {
        #[doc = concat!("The kind of [`", stringify!($alias), "`].")]
        #[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
        pub enum $kind {}

        impl sealed::Sealed for $kind {}

        impl IdKind for $kind {
            const PREFIX: &'static str = $prefix;
            const TYPE_NAME: &'static str = stringify!($alias);
        }

        #[doc = $doc]
        pub type $alias = PrefixedId<$kind>;
    };
}

id_kind!(
    CallKind,
    CallId,
    "c_",
    "Identifies a call: `c_` + UUID version 7."
);
id_kind!(
    RegKind,
    RegId,
    "r_",
    "Identifies a registration: `r_` + UUID version 7, chosen by the node."
);
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum IdError {
    #[error("identifier is empty")]
    Empty,
    #[error("identifier contains whitespace")]
    ContainsWhitespace,
    #[error("identifier must start with `{expected}`")]
    WrongPrefix { expected: &'static str },
    #[error("identifier must continue with a lowercase, hyphenated UUID")]
    MalformedUuid,
    #[error("identifier must hold a version 7 UUID, found version {found}")]
    WrongUuidVersion { found: usize },
    #[error("identifier must hold an RFC 9562 variant UUID")]
    WrongUuidVariant,
}

const UUID_TEXT_LENGTH: usize = 36;
const UUID_HYPHEN_POSITIONS: [usize; 4] = [8, 13, 18, 23];

impl<K: IdKind> PrefixedId<K> {
    /// A new identifier from the system clock and a random source.
    pub fn generate() -> Self {
        Self {
            uuid: Uuid::now_v7(),
            kind: PhantomData,
        }
    }

    pub fn as_uuid(&self) -> Uuid {
        self.uuid
    }

    /// An identifier of the same kind over `uuid`, which the caller keeps a version 7, RFC 9562 variant UUID.
    pub(super) fn with_uuid(uuid: Uuid) -> Self {
        Self {
            uuid,
            kind: PhantomData,
        }
    }
}

impl<K: IdKind> TryFrom<Uuid> for PrefixedId<K> {
    type Error = IdError;

    fn try_from(uuid: Uuid) -> Result<Self, Self::Error> {
        match uuid.get_version_num() {
            7 => {}
            found => return Err(IdError::WrongUuidVersion { found }),
        }
        if uuid.get_variant() != Variant::RFC4122 {
            return Err(IdError::WrongUuidVariant);
        }
        Ok(Self {
            uuid,
            kind: PhantomData,
        })
    }
}

impl<K: IdKind> FromStr for PrefixedId<K> {
    type Err = IdError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text.is_empty() {
            return Err(IdError::Empty);
        }
        if text.chars().any(char::is_whitespace) {
            return Err(IdError::ContainsWhitespace);
        }
        let uuid_text = text.strip_prefix(K::PREFIX).ok_or(IdError::WrongPrefix {
            expected: K::PREFIX,
        })?;
        Self::try_from(parse_canonical_uuid(uuid_text)?)
    }
}

impl<K: IdKind> TryFrom<&str> for PrefixedId<K> {
    type Error = IdError;

    fn try_from(text: &str) -> Result<Self, Self::Error> {
        text.parse()
    }
}

/// Accepts only the lowercase hyphenated form, which `uuid` alone would not enforce.
fn parse_canonical_uuid(text: &str) -> Result<Uuid, IdError> {
    let is_canonical = text.len() == UUID_TEXT_LENGTH
        && text.bytes().enumerate().all(|(position, byte)| {
            if UUID_HYPHEN_POSITIONS.contains(&position) {
                byte == b'-'
            } else {
                matches!(byte, b'0'..=b'9' | b'a'..=b'f')
            }
        });
    if !is_canonical {
        return Err(IdError::MalformedUuid);
    }
    Uuid::parse_str(text).map_err(|_canonical_text_always_parses| IdError::MalformedUuid)
}

impl<K: IdKind> fmt::Display for PrefixedId<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}", K::PREFIX, self.uuid.as_hyphenated())
    }
}

impl<K: IdKind> fmt::Debug for PrefixedId<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple(K::TYPE_NAME)
            .field(&self.to_string())
            .finish()
    }
}

#[cfg(test)]
#[path = "prefixed_id_test.rs"]
mod prefixed_id_test;
