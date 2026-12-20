//! Config values held as the type that validates them, so an invalid value is a parse error at its YAML
//! location. Types from other crates are read through [`Parsed`]; use the functions here as
//! `#[serde(deserialize_with = "crate::parsed::…")]`.

use std::fmt;
use std::marker::PhantomData;
use std::str::FromStr;

use ostrel_gateway_proto::identifiers::GroupName;
use serde::de::{self, Deserialize, Deserializer, Visitor};
use serde::ser::{Serialize, Serializer};

/// A value read from config. Each type it can hold has its own `Deserialize` implementation.
pub(crate) struct Parsed<T>(pub(crate) T);

pub(crate) fn value<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    Parsed<T>: Deserialize<'de>,
{
    Parsed::<T>::deserialize(deserializer).map(|Parsed(value)| value)
}

/// YAML `null` is `None`.
pub(crate) fn optional<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    Parsed<T>: Deserialize<'de>,
{
    Option::<Parsed<T>>::deserialize(deserializer).map(|parsed| parsed.map(|Parsed(value)| value))
}

pub(crate) fn list<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    Parsed<T>: Deserialize<'de>,
{
    Vec::<Parsed<T>>::deserialize(deserializer)
        .map(|values| values.into_iter().map(|Parsed(value)| value).collect())
}

/// Reads a string through `T::from_str`. A rejected string is reported as an invalid value, which keeps
/// its YAML location; the message names `expected` and the reason.
pub(crate) fn from_str<'de, D, T>(deserializer: D, expected: &'static str) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: FromStr,
    T::Err: fmt::Display,
{
    deserializer.deserialize_str(FromStrVisitor {
        expected,
        parsed: PhantomData,
    })
}

struct FromStrVisitor<T> {
    expected: &'static str,
    parsed: PhantomData<T>,
}

impl<T> Visitor<'_> for FromStrVisitor<T>
where
    T: FromStr,
    T::Err: fmt::Display,
{
    type Value = T;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.expected)
    }

    fn visit_str<E: de::Error>(self, text: &str) -> Result<T, E> {
        text.parse().map_err(|reason| {
            E::invalid_value(
                de::Unexpected::Str(text),
                &Because {
                    expected: &self,
                    reason: &reason,
                },
            )
        })
    }
}

/// What a rejected string was expected to be, followed by why it was rejected.
struct Because<'a, R> {
    expected: &'a dyn de::Expected,
    reason: &'a R,
}

impl<R: fmt::Display> de::Expected for Because<'_, R> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} ({})", self.expected, self.reason)
    }
}

/// The text config writes a value read through [`Parsed`] with; reading it back gives the value.
pub(crate) trait ConfigName {
    fn config_name(&self) -> &str;
}

impl ConfigName for GroupName {
    fn config_name(&self) -> &str {
        self.as_str()
    }
}

pub(crate) fn serialize_value<S: Serializer, T: ConfigName>(
    value: &T,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(value.config_name())
}

#[expect(
    clippy::ref_option,
    reason = "serde passes a field to `serialize_with` by reference"
)]
pub(crate) fn serialize_optional<S: Serializer, T: ConfigName>(
    value: &Option<T>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    value
        .as_ref()
        .map(ConfigName::config_name)
        .serialize(serializer)
}

pub(crate) fn serialize_list<S: Serializer, T: ConfigName>(
    values: &[T],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.collect_seq(values.iter().map(ConfigName::config_name))
}

impl<'de> Deserialize<'de> for Parsed<GroupName> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        from_str(deserializer, "a group name").map(Self)
    }
}

#[cfg(test)]
#[path = "parsed_test.rs"]
mod parsed_test;
