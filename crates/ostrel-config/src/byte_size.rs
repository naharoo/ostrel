use std::fmt;
use std::str::FromStr;

use serde::de::{self, Deserialize, Deserializer, Visitor};

/// A number of bytes, written in config as an integer or as a string with an IEC unit (`"16MiB"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ByteSize(u64);

const KIB: u64 = 1 << 10;
const MIB: u64 = 1 << 20;

const IEC_UNITS: [(&str, u64); 4] = [
    ("KiB", KIB),
    ("MiB", MIB),
    ("GiB", 1 << 30),
    ("TiB", 1 << 40),
];

impl ByteSize {
    pub const fn from_bytes(bytes: u64) -> Self {
        Self(bytes)
    }

    /// Takes a `u32` so that the count in bytes always fits.
    pub const fn from_kib(kib: u32) -> Self {
        Self(kib as u64 * KIB)
    }

    /// Takes a `u32` so that the count in bytes always fits.
    pub const fn from_mib(mib: u32) -> Self {
        Self(mib as u64 * MIB)
    }

    pub const fn bytes(self) -> u64 {
        self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ByteSizeError {
    #[error("size is empty")]
    Empty,
    #[error("size `{input}` does not start with a number of units")]
    MissingNumber { input: String },
    #[error("size `{input}` has no unit; write an integer for bytes or use KiB, MiB, GiB or TiB")]
    MissingUnit { input: String },
    #[error("unknown size unit `{unit}` in `{input}`; use KiB, MiB, GiB or TiB")]
    UnknownUnit { input: String, unit: String },
    #[error("size `{input}` does not fit in 64 bits")]
    Overflow { input: String },
}

impl FromStr for ByteSize {
    type Err = ByteSizeError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        if input.is_empty() {
            return Err(ByteSizeError::Empty);
        }
        let digits_end = input
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(input.len());
        let (digits, unit) = input.split_at(digits_end);
        if digits.is_empty() {
            return Err(ByteSizeError::MissingNumber {
                input: input.to_owned(),
            });
        }
        if unit.is_empty() {
            return Err(ByteSizeError::MissingUnit {
                input: input.to_owned(),
            });
        }
        let multiplier = IEC_UNITS
            .iter()
            .find_map(|&(name, multiplier)| (name == unit).then_some(multiplier))
            .ok_or_else(|| ByteSizeError::UnknownUnit {
                input: input.to_owned(),
                unit: unit.to_owned(),
            })?;
        digits
            .parse::<u64>()
            .ok()
            .and_then(|count| count.checked_mul(multiplier))
            .map(Self)
            .ok_or_else(|| ByteSizeError::Overflow {
                input: input.to_owned(),
            })
    }
}

impl<'de> Deserialize<'de> for ByteSize {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(ByteSizeVisitor)
    }
}

struct ByteSizeVisitor;

impl Visitor<'_> for ByteSizeVisitor {
    type Value = ByteSize;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a size in bytes or a string with an IEC unit such as \"16MiB\"")
    }

    fn visit_u64<E: de::Error>(self, bytes: u64) -> Result<ByteSize, E> {
        Ok(ByteSize(bytes))
    }

    fn visit_i64<E: de::Error>(self, bytes: i64) -> Result<ByteSize, E> {
        u64::try_from(bytes)
            .ok()
            .map(ByteSize)
            .ok_or_else(|| E::invalid_value(de::Unexpected::Signed(bytes), &self))
    }

    fn visit_str<E: de::Error>(self, input: &str) -> Result<ByteSize, E> {
        input.parse().map_err(E::custom)
    }
}

impl serde::Serialize for ByteSize {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u64(self.0)
    }
}

#[cfg(test)]
#[path = "byte_size_test.rs"]
mod byte_size_test;
