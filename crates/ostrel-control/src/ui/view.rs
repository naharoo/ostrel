//! What a template reads of the answer of a route: the JSON the Admin API gave, with the accessors a template
//! calls and the small renderings every page shares (an instant, how long ago it was, a shortened id).

use serde_json::Value;

const MICROS: i64 = 1_000_000;
const MINUTE: i64 = 60;
const HOUR: i64 = 3_600;
const DAY: i64 = 86_400;

/// A value of an answer, and the instant the answer was read, which relative times are told from.
#[derive(Debug, Clone)]
pub(super) struct J {
    value: Value,
    now: i64,
}

impl J {
    pub(super) fn new(value: Value, now_us: i64) -> Self {
        Self { value, now: now_us }
    }

    fn child(&self, value: Value) -> Self {
        Self {
            value,
            now: self.now,
        }
    }

    fn member(&self, key: &str) -> Option<&Value> {
        self.value.get(key)
    }

    /// The member as text: a string as it is, a number or a flag as it is written, and nothing as empty.
    pub(super) fn s(&self, key: &str) -> String {
        match self.member(key) {
            Some(Value::String(text)) => text.clone(),
            Some(Value::Number(number)) => number.to_string(),
            Some(Value::Bool(flag)) => flag.to_string(),
            Some(Value::Null | Value::Array(_) | Value::Object(_)) | None => String::new(),
        }
    }

    pub(super) fn n(&self, key: &str) -> i64 {
        self.member(key).and_then(Value::as_i64).unwrap_or(0)
    }

    pub(super) fn b(&self, key: &str) -> bool {
        self.member(key).and_then(Value::as_bool).unwrap_or(false)
    }

    pub(super) fn has(&self, key: &str) -> bool {
        self.member(key).is_some_and(|value| !value.is_null())
    }

    /// The member that is an object, or an empty one.
    pub(super) fn at(&self, key: &str) -> Self {
        self.child(self.member(key).cloned().unwrap_or(Value::Null))
    }

    pub(super) fn list(&self, key: &str) -> Vec<Self> {
        self.member(key)
            .and_then(Value::as_array)
            .map_or_else(Vec::new, |items| {
                items.iter().map(|item| self.child(item.clone())).collect()
            })
    }

    /// The names of the members of an object, in order.
    pub(super) fn keys(&self, key: &str) -> Vec<String> {
        self.member(key)
            .and_then(Value::as_object)
            .map_or_else(Vec::new, |object| object.keys().cloned().collect())
    }

    /// The text of a string in a list member.
    pub(super) fn strings(&self, key: &str) -> Vec<String> {
        self.member(key)
            .and_then(Value::as_array)
            .map_or_else(Vec::new, |items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_owned))
                    .collect()
            })
    }

    /// The member as an instant in UTC, or empty where it is absent.
    pub(super) fn time(&self, key: &str) -> String {
        if self.has(key) {
            utc(self.n(key))
        } else {
            String::new()
        }
    }

    /// How long ago the instant a member names was, or when it comes.
    pub(super) fn ago(&self, key: &str) -> String {
        if self.has(key) {
            relative_to(self.now, self.n(key))
        } else {
            String::new()
        }
    }

    /// `prefix` and the member, percent-encoded: the address of the page of what the member names.
    pub(super) fn link(&self, prefix: &str, key: &str) -> String {
        format!("{prefix}{}", super::form::encode(&self.s(key)))
    }

    pub(super) fn short(&self, key: &str) -> String {
        short_id(&self.s(key))
    }

    pub(super) fn state_class(&self, key: &str) -> &'static str {
        state_class(&self.s(key))
    }

    pub(super) fn tone(&self, key: &str) -> &'static str {
        outcome_tone(&self.s(key))
    }

    pub(super) fn op_pkg(&self, key: &str) -> String {
        op_parts(&self.s(key)).0
    }

    pub(super) fn op_svc(&self, key: &str) -> String {
        op_parts(&self.s(key)).1
    }

    /// The member as a value is written: a string as it is, anything else as compact JSON.
    pub(super) fn show(&self, key: &str) -> String {
        match self.member(key) {
            Some(Value::String(text)) => text.clone(),
            Some(Value::Null) | None => "—".to_owned(),
            Some(other) => other.to_string(),
        }
    }

    /// The member written as JSON text, indented.
    pub(super) fn pretty(&self, key: &str) -> String {
        self.member(key)
            .and_then(|value| serde_json::to_string_pretty(value).ok())
            .unwrap_or_default()
    }
}

/// The instant `micros` after the Unix epoch as `YYYY-MM-DD HH:MM:SS UTC`; one before it as the epoch.
pub(super) fn utc(micros: i64) -> String {
    let seconds = micros.max(0).div_euclid(MICROS);
    let days = seconds.div_euclid(DAY);
    let of_day = seconds.rem_euclid(DAY);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",
        of_day / HOUR,
        of_day % HOUR / MINUTE,
        of_day % MINUTE
    )
}

/// The proleptic Gregorian date of the day `days` after 1970-01-01.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// How far `at` is from `now`, in the largest unit that fits.
pub(super) fn relative_to(now: i64, at: i64) -> String {
    let difference = (at - now).div_euclid(MICROS);
    if difference == 0 {
        return "now".to_owned();
    }
    let span = difference.abs();
    let (count, unit) = if span < MINUTE {
        (span, "s")
    } else if span < HOUR {
        (span / MINUTE, "min")
    } else if span < DAY {
        (span / HOUR, "h")
    } else {
        (span / DAY, "d")
    };
    if difference < 0 {
        format!("{count} {unit} ago")
    } else {
        format!("in {count} {unit}")
    }
}

/// An id as the tables show it: its prefix and its last six characters; the whole id is in a tooltip.
pub(super) fn short_id(id: &str) -> String {
    let characters: Vec<char> = id.chars().collect();
    let Some((prefix, _rest)) = id.split_once('_') else {
        return id.to_owned();
    };
    if characters.len() <= prefix.chars().count() + 1 + 6 {
        return id.to_owned();
    }
    let tail: String = characters.iter().skip(characters.len() - 6).collect();
    format!("{prefix}_…{tail}")
}

/// An op id as its package and its service and method, which the tables set in two weights.
pub(super) fn op_parts(op: &str) -> (String, String) {
    let Some((qualified, method)) = op.split_once('/') else {
        return (String::new(), op.to_owned());
    };
    match qualified.rsplit_once('.') {
        Some((package, service)) => (format!("{package}."), format!("{service}/{method}")),
        None => (String::new(), op.to_owned()),
    }
}

/// The class of the badge of a call state.
pub(super) fn state_class(state: &str) -> &'static str {
    match state {
        "RUNNING" => "st-running",
        "COMPLETED" => "st-completed",
        "BACKOFF" => "st-backoff",
        "WAITING" => "st-waiting",
        "QUEUED" | "ADMITTED" => "st-queued",
        _other => "st-queued",
    }
}

/// The tone of the badge of an outcome code.
pub(super) fn outcome_tone(code: &str) -> &'static str {
    match code {
        "OK" => "oc-ok",
        "CANCELLED" | "NOT_EXECUTED" => "oc-neutral",
        "DEADLINE_EXCEEDED" | "RETRIES_EXHAUSTED" | "APP_ERROR" => "oc-warn",
        _other => "oc-bad",
    }
}

#[cfg(test)]
#[path = "view_test.rs"]
mod view_test;
