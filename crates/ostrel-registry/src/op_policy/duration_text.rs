//! Placeholder duration text until `ostrel-config` publishes the one duration parser that config and
//! contract options share; both functions are replaced by it and this module deleted.

use std::time::Duration;

const UNITS: [(&str, u64); 5] = [
    ("d", 86_400_000),
    ("h", 3_600_000),
    ("m", 60_000),
    ("s", 1_000),
    ("ms", 1),
];

/// Accepts `0` or space-separated `<digits><unit>` parts with unit `d`, `h`, `m`, `s` or `ms`, summed.
pub(crate) fn placeholder_parse_duration(text: &str) -> Option<Duration> {
    if text == "0" {
        return Some(Duration::ZERO);
    }
    let mut total_ms: u64 = 0;
    for part in text.split(' ') {
        let digits_end = part.find(|c: char| !c.is_ascii_digit())?;
        let (digits, unit) = part.split_at(digits_end);
        let count: u64 = digits.parse().ok()?;
        let unit_ms = UNITS
            .iter()
            .find_map(|&(name, unit_ms)| (name == unit).then_some(unit_ms))?;
        total_ms = total_ms.checked_add(count.checked_mul(unit_ms)?)?;
    }
    Some(Duration::from_millis(total_ms))
}

/// The largest units first, e.g. `1h 30m`; `0s` for zero. Sub-millisecond precision is dropped.
pub(crate) fn placeholder_format_duration(duration: Duration) -> String {
    let mut remaining_ms = u64::try_from(duration.as_millis()).unwrap_or(u64::MAX);
    let mut parts = Vec::new();
    for (name, unit_ms) in UNITS {
        let count = remaining_ms / unit_ms;
        if count > 0 {
            parts.push(format!("{count}{name}"));
            remaining_ms %= unit_ms;
        }
    }
    if parts.is_empty() {
        "0s".to_owned()
    } else {
        parts.join(" ")
    }
}

#[cfg(test)]
#[path = "duration_text_test.rs"]
mod duration_text_test;
