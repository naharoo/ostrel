use std::cmp::Ordering;
use std::fmt;
use std::time::Duration;

use serde::de::{self, Deserialize, Deserializer, Visitor};

/// Parses a duration as written in config and in contract options.
///
/// The grammar is one or more components `<digits><unit>` with nothing between them, where the unit
/// is `d` (24 hours), `h`, `m` (minutes), `s` or `ms`: `"250ms"`, `"30s"`, `"15m"`, `"1h30m"`, `"7d"`.
/// Units are case-sensitive, appear from largest to smallest and at most once each. Leading zeros
/// are allowed and `"0s"` is zero.
///
/// # Errors
///
/// Returns a [`DurationError`] for an empty string, a number without a unit (including a bare
/// `"0"`), a unit without a number, a unit outside the list above, any other character (signs,
/// fractions, whitespace, separators), a repeated or ascending unit, and a total beyond
/// [`Duration::MAX`].
pub fn parse_duration(input: &str) -> Result<Duration, DurationError> {
    let mut rest = input;
    let mut previous_unit = None;
    let mut total = Duration::ZERO;
    loop {
        let (count, after_count) = split_count(input, rest)?;
        let (unit, after_unit) = split_unit(input, after_count)?;
        check_unit_order(input, previous_unit, unit)?;
        total = unit
            .times(count)
            .and_then(|component| total.checked_add(component))
            .ok_or_else(|| DurationError::Overflow {
                input: input.to_owned(),
            })?;
        if after_unit.is_empty() {
            return Ok(total);
        }
        previous_unit = Some(unit);
        rest = after_unit;
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DurationError {
    #[error("duration is empty")]
    Empty,
    #[error("duration unit in `{input}` is not preceded by a number")]
    MissingNumber { input: String },
    #[error("duration `{input}` has no unit; use ms, s, m, h or d, as in \"30s\"")]
    MissingUnit { input: String },
    #[error("unknown duration unit `{unit}` in `{input}`; use ms, s, m, h or d")]
    UnknownUnit { input: String, unit: String },
    #[error(
        "unexpected character {character:?} in duration `{input}`; write components such as \"1h30m\" without spaces, signs or fractions"
    )]
    UnexpectedCharacter { input: String, character: char },
    #[error("unit `{unit}` appears more than once in duration `{input}`")]
    DuplicateUnit { input: String, unit: String },
    #[error("unit `{unit}` in duration `{input}` must come before smaller units")]
    UnitOutOfOrder { input: String, unit: String },
    #[error("duration `{input}` is too large")]
    Overflow { input: String },
}

/// Declared from largest to smallest, so the derived order is the order units must appear in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Unit {
    Days,
    Hours,
    Minutes,
    Seconds,
    Milliseconds,
}

impl Unit {
    const LARGEST_FIRST: [Self; 5] = [
        Self::Days,
        Self::Hours,
        Self::Minutes,
        Self::Seconds,
        Self::Milliseconds,
    ];

    fn from_symbol(symbol: &str) -> Option<Self> {
        match symbol {
            "d" => Some(Self::Days),
            "h" => Some(Self::Hours),
            "m" => Some(Self::Minutes),
            "s" => Some(Self::Seconds),
            "ms" => Some(Self::Milliseconds),
            _ => None,
        }
    }

    fn symbol(self) -> &'static str {
        match self {
            Self::Days => "d",
            Self::Hours => "h",
            Self::Minutes => "m",
            Self::Seconds => "s",
            Self::Milliseconds => "ms",
        }
    }

    fn milliseconds(self) -> u64 {
        match self {
            Self::Days => 86_400_000,
            Self::Hours => 3_600_000,
            Self::Minutes => 60_000,
            Self::Seconds => 1_000,
            Self::Milliseconds => 1,
        }
    }

    fn times(self, count: u64) -> Option<Duration> {
        match self {
            Self::Milliseconds => Some(Duration::from_millis(count)),
            Self::Days | Self::Hours | Self::Minutes | Self::Seconds => count
                .checked_mul(self.milliseconds() / 1_000)
                .map(Duration::from_secs),
        }
    }
}

/// Writes `duration` in the canonical form of the [`parse_duration`] grammar: every non-zero
/// component from the largest unit to the smallest, so `90` minutes is `"1h30m"` and zero is
/// `"0s"`. Parsing the result gives back `duration`.
///
/// # Errors
///
/// Returns [`DurationFormatError::SubMillisecond`] when `duration` is not a whole number of
/// milliseconds, since the grammar cannot express the rest.
pub fn format_duration(duration: Duration) -> Result<String, DurationFormatError> {
    if !duration
        .subsec_nanos()
        .is_multiple_of(NANOS_PER_MILLISECOND)
    {
        return Err(DurationFormatError::SubMillisecond { duration });
    }
    if duration.is_zero() {
        return Ok("0s".to_owned());
    }
    let mut remaining = duration.as_millis();
    let mut text = String::new();
    for unit in Unit::LARGEST_FIRST {
        let length = u128::from(unit.milliseconds());
        let count = remaining / length;
        remaining %= length;
        if count > 0 {
            text.push_str(&count.to_string());
            text.push_str(unit.symbol());
        }
    }
    Ok(text)
}

const NANOS_PER_MILLISECOND: u32 = 1_000_000;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DurationFormatError {
    #[error(
        "duration {duration:?} has a sub-millisecond part, which the duration grammar cannot express"
    )]
    SubMillisecond { duration: Duration },
}

fn split_count<'a>(input: &str, rest: &'a str) -> Result<(u64, &'a str), DurationError> {
    let digits_end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    let (digits, after) = rest.split_at(digits_end);
    if digits.is_empty() {
        return Err(match rest.chars().next() {
            None => DurationError::Empty,
            Some(letter) if letter.is_ascii_alphabetic() => DurationError::MissingNumber {
                input: input.to_owned(),
            },
            Some(character) => unexpected(input, character),
        });
    }
    let count = digits.parse().ok().ok_or_else(|| DurationError::Overflow {
        input: input.to_owned(),
    })?;
    Ok((count, after))
}

fn split_unit<'a>(input: &str, rest: &'a str) -> Result<(Unit, &'a str), DurationError> {
    let letters_end = rest
        .find(|c: char| !c.is_ascii_alphabetic())
        .unwrap_or(rest.len());
    let (letters, after) = rest.split_at(letters_end);
    if letters.is_empty() {
        return Err(match rest.chars().next() {
            None => DurationError::MissingUnit {
                input: input.to_owned(),
            },
            Some(character) => unexpected(input, character),
        });
    }
    let unit = Unit::from_symbol(letters).ok_or_else(|| DurationError::UnknownUnit {
        input: input.to_owned(),
        unit: letters.to_owned(),
    })?;
    Ok((unit, after))
}

fn check_unit_order(input: &str, previous: Option<Unit>, unit: Unit) -> Result<(), DurationError> {
    match previous.map(|previous| unit.cmp(&previous)) {
        None | Some(Ordering::Greater) => Ok(()),
        Some(Ordering::Equal) => Err(DurationError::DuplicateUnit {
            input: input.to_owned(),
            unit: unit.symbol().to_owned(),
        }),
        Some(Ordering::Less) => Err(DurationError::UnitOutOfOrder {
            input: input.to_owned(),
            unit: unit.symbol().to_owned(),
        }),
    }
}

fn unexpected(input: &str, character: char) -> DurationError {
    DurationError::UnexpectedCharacter {
        input: input.to_owned(),
        character,
    }
}

/// Deserializes a config duration; use as `#[serde(with = "crate::duration")]`.
pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Duration, D::Error> {
    deserializer.deserialize_str(DurationVisitor)
}

/// Deserializes an optional config duration, where YAML `null` is `None`; use as
/// `#[serde(default, with = "crate::duration::option")]`.
pub(crate) mod option {
    use std::time::Duration;

    use serde::{Deserialize, Deserializer};

    use super::ConfigDuration;

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Duration>, D::Error> {
        Ok(Option::<ConfigDuration>::deserialize(deserializer)?
            .map(|ConfigDuration(duration)| duration))
    }
}

struct ConfigDuration(Duration);

impl<'de> Deserialize<'de> for ConfigDuration {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize(deserializer).map(Self)
    }
}

struct DurationVisitor;

impl Visitor<'_> for DurationVisitor {
    type Value = Duration;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a duration such as \"30s\"")
    }

    fn visit_str<E: de::Error>(self, input: &str) -> Result<Duration, E> {
        parse_duration(input).map_err(|error| {
            E::invalid_value(de::Unexpected::Str(input), &ExpectedDuration(&error))
        })
    }
}

/// What a rejected duration string was expected to be, followed by why it was rejected.
struct ExpectedDuration<'a>(&'a DurationError);

impl de::Expected for ExpectedDuration<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        DurationVisitor.expecting(formatter)?;
        write!(formatter, " ({})", self.0)
    }
}

#[cfg(test)]
#[path = "duration_test.rs"]
mod duration_test;
