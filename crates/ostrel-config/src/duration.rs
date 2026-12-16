use std::cmp::Ordering;
use std::fmt;
use std::str::FromStr;
use std::time::Duration;

use serde::{Deserialize, Deserializer};

/// A length of time in whole milliseconds, as the Ostrel duration grammar writes it in config, contract
/// options and duration headers. Displays in the grammar's canonical form; convert it into a [`Duration`]
/// where time is measured.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ConfigDuration(Duration);

impl ConfigDuration {
    pub const ZERO: Self = Self(Duration::ZERO);
    /// The longest duration with no sub-millisecond part.
    pub const MAX: Self = Self(Duration::new(u64::MAX, 999 * NANOS_PER_MILLISECOND));

    pub const fn from_millis(millis: u64) -> Self {
        Self(Duration::from_millis(millis))
    }

    pub const fn from_secs(secs: u64) -> Self {
        Self(Duration::from_secs(secs))
    }

    /// Takes a `u32` so that the count in seconds always fits.
    pub const fn from_mins(mins: u32) -> Self {
        Self::from_secs(mins as u64 * 60)
    }

    /// Takes a `u32` so that the count in seconds always fits.
    pub const fn from_hours(hours: u32) -> Self {
        Self::from_secs(hours as u64 * 3_600)
    }

    /// Takes a `u32` so that the count in seconds always fits.
    pub const fn from_days(days: u32) -> Self {
        Self::from_secs(days as u64 * 86_400)
    }

    pub const fn is_zero(self) -> bool {
        self.0.is_zero()
    }

    pub const fn as_duration(self) -> Duration {
        self.0
    }

    // Whole milliseconds stay whole under addition and multiplication, and no whole number of
    // milliseconds lies between `MAX` and `Duration::MAX`, so the std checked operations keep the
    // invariant.

    /// `None` when the product exceeds [`ConfigDuration::MAX`].
    pub fn checked_mul(self, factor: u32) -> Option<Self> {
        self.0.checked_mul(factor).map(Self)
    }

    fn checked_add(self, other: Self) -> Option<Self> {
        self.0.checked_add(other.0).map(Self)
    }
}

impl From<ConfigDuration> for Duration {
    fn from(duration: ConfigDuration) -> Self {
        duration.0
    }
}

impl fmt::Display for ConfigDuration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&format_duration(*self))
    }
}

impl FromStr for ConfigDuration {
    type Err = DurationError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        parse_duration(input)
    }
}

/// Reads a YAML string through [`parse_duration`]; YAML numbers are rejected.
impl<'de> Deserialize<'de> for ConfigDuration {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        crate::parsed::from_str(deserializer, "a duration such as \"30s\"")
    }
}

/// Parses a duration as written in config, in contract options and in duration headers.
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
/// [`ConfigDuration::MAX`].
pub fn parse_duration(input: &str) -> Result<ConfigDuration, DurationError> {
    let mut rest = input;
    let mut previous_unit = None;
    let mut total = ConfigDuration::ZERO;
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

    fn times(self, count: u64) -> Option<ConfigDuration> {
        match self {
            Self::Milliseconds => Some(ConfigDuration::from_millis(count)),
            Self::Days | Self::Hours | Self::Minutes | Self::Seconds => count
                .checked_mul(self.milliseconds() / 1_000)
                .map(ConfigDuration::from_secs),
        }
    }
}

/// Writes `duration` in the canonical form of the [`parse_duration`] grammar: every non-zero
/// component from the largest unit to the smallest, so `90` minutes is `"1h30m"` and zero is
/// `"0s"`. Parsing the result gives back `duration`.
pub fn format_duration(duration: ConfigDuration) -> String {
    if duration.is_zero() {
        return "0s".to_owned();
    }
    let mut remaining = duration.0.as_millis();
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
    text
}

const NANOS_PER_MILLISECOND: u32 = 1_000_000;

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

impl serde::Serialize for ConfigDuration {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&format_duration(*self))
    }
}

#[cfg(test)]
#[path = "duration_test.rs"]
mod duration_test;
