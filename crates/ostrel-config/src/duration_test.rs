use std::fmt::Write as _;
use std::time::Duration;

use proptest::prelude::*;

use super::*;

fn rejected(input: &str) -> DurationError {
    parse_duration(input).unwrap_err()
}

#[test]
fn parses_each_unit() {
    assert_eq!(parse_duration("10ms"), Ok(Duration::from_millis(10)));
    assert_eq!(parse_duration("30s"), Ok(Duration::from_secs(30)));
    assert_eq!(parse_duration("15m"), Ok(Duration::from_mins(15)));
    assert_eq!(parse_duration("4h"), Ok(Duration::from_hours(4)));
    assert_eq!(parse_duration("7d"), Ok(Duration::from_hours(168)));
}

#[test]
fn parses_zero_with_a_unit() {
    assert_eq!(parse_duration("0s"), Ok(Duration::ZERO));
    assert_eq!(parse_duration("0ms"), Ok(Duration::ZERO));
}

#[test]
fn parses_values_that_a_larger_unit_could_express() {
    assert_eq!(parse_duration("60s"), Ok(Duration::from_mins(1)));
    assert_eq!(parse_duration("1500ms"), Ok(Duration::from_millis(1500)));
    assert_eq!(parse_duration("48h"), parse_duration("2d"));
}

#[test]
fn parses_leading_zeros() {
    assert_eq!(parse_duration("05s"), Ok(Duration::from_secs(5)));
}

#[test]
fn parses_components_in_descending_unit_order() {
    assert_eq!(parse_duration("1h30m"), Ok(Duration::from_mins(90)));
    assert_eq!(
        parse_duration("1d2h3m4s5ms"),
        Ok(Duration::from_secs(86_400 + 2 * 3_600 + 3 * 60 + 4) + Duration::from_millis(5))
    );
    assert_eq!(
        parse_duration("2m500ms"),
        Ok(Duration::from_millis(120_500))
    );
}

#[test]
fn rejects_empty_input() {
    assert_eq!(rejected(""), DurationError::Empty);
}

#[test]
fn rejects_number_without_unit() {
    assert_eq!(
        rejected("30"),
        DurationError::MissingUnit {
            input: "30".to_owned()
        }
    );
}

#[test]
fn rejects_bare_zero() {
    assert_eq!(
        rejected("0"),
        DurationError::MissingUnit {
            input: "0".to_owned()
        }
    );
}

#[test]
fn rejects_trailing_number_without_unit() {
    assert_eq!(
        rejected("1h30"),
        DurationError::MissingUnit {
            input: "1h30".to_owned()
        }
    );
}

#[test]
fn rejects_unit_without_number() {
    assert_eq!(
        rejected("s"),
        DurationError::MissingNumber {
            input: "s".to_owned()
        }
    );
}

#[test]
fn rejects_unknown_units() {
    for (input, unit) in [
        ("5us", "us"),
        ("5ns", "ns"),
        ("2w", "w"),
        ("1y", "y"),
        ("5min", "min"),
        ("5sec", "sec"),
        ("30fortnights", "fortnights"),
    ] {
        assert_eq!(
            rejected(input),
            DurationError::UnknownUnit {
                input: input.to_owned(),
                unit: unit.to_owned()
            },
            "{input}"
        );
    }
}

#[test]
fn rejects_unit_in_wrong_case() {
    assert_eq!(
        rejected("5S"),
        DurationError::UnknownUnit {
            input: "5S".to_owned(),
            unit: "S".to_owned()
        }
    );
}

#[test]
fn rejects_trailing_letters_after_a_unit() {
    assert_eq!(
        rejected("5sx"),
        DurationError::UnknownUnit {
            input: "5sx".to_owned(),
            unit: "sx".to_owned()
        }
    );
}

#[test]
fn rejects_negative_duration() {
    assert_eq!(
        rejected("-5s"),
        DurationError::UnexpectedCharacter {
            input: "-5s".to_owned(),
            character: '-'
        }
    );
}

#[test]
fn rejects_explicit_plus_sign() {
    assert_eq!(
        rejected("+5s"),
        DurationError::UnexpectedCharacter {
            input: "+5s".to_owned(),
            character: '+'
        }
    );
}

#[test]
fn rejects_fraction() {
    assert_eq!(
        rejected("1.5s"),
        DurationError::UnexpectedCharacter {
            input: "1.5s".to_owned(),
            character: '.'
        }
    );
}

#[test]
fn rejects_whitespace_between_number_and_unit() {
    assert_eq!(
        rejected("5 s"),
        DurationError::UnexpectedCharacter {
            input: "5 s".to_owned(),
            character: ' '
        }
    );
}

#[test]
fn rejects_whitespace_between_components() {
    assert_eq!(
        rejected("1h 30m"),
        DurationError::UnexpectedCharacter {
            input: "1h 30m".to_owned(),
            character: ' '
        }
    );
}

#[test]
fn rejects_leading_and_trailing_whitespace() {
    for input in [" 5s", "5s ", "5s\n"] {
        assert!(
            matches!(
                rejected(input),
                DurationError::UnexpectedCharacter { character, .. } if character.is_whitespace()
            ),
            "{input:?}"
        );
    }
}

#[test]
fn rejects_trailing_punctuation() {
    assert_eq!(
        rejected("5s!"),
        DurationError::UnexpectedCharacter {
            input: "5s!".to_owned(),
            character: '!'
        }
    );
}

#[test]
fn rejects_digit_separators() {
    assert_eq!(
        rejected("1_000ms"),
        DurationError::UnexpectedCharacter {
            input: "1_000ms".to_owned(),
            character: '_'
        }
    );
}

#[test]
fn rejects_non_ascii_unit() {
    assert_eq!(
        rejected("5µs"),
        DurationError::UnexpectedCharacter {
            input: "5µs".to_owned(),
            character: 'µ'
        }
    );
}

#[test]
fn rejects_duplicate_unit() {
    assert_eq!(
        rejected("1s1s"),
        DurationError::DuplicateUnit {
            input: "1s1s".to_owned(),
            unit: "s".to_owned()
        }
    );
}

#[test]
fn rejects_units_in_ascending_order() {
    assert_eq!(
        rejected("30m1h"),
        DurationError::UnitOutOfOrder {
            input: "30m1h".to_owned(),
            unit: "h".to_owned()
        }
    );
}

#[test]
fn rejects_number_overflowing_u64() {
    assert_eq!(
        rejected("18446744073709551616ms"),
        DurationError::Overflow {
            input: "18446744073709551616ms".to_owned()
        }
    );
}

#[test]
fn accepts_largest_count_of_milliseconds() {
    assert_eq!(
        parse_duration("18446744073709551615ms"),
        Ok(Duration::from_millis(u64::MAX))
    );
}

#[test]
fn accepts_largest_count_of_seconds() {
    assert_eq!(
        parse_duration("18446744073709551615s"),
        Ok(Duration::from_secs(u64::MAX))
    );
}

#[test]
fn rejects_component_overflowing_seconds() {
    assert_eq!(
        rejected("18446744073709551615m"),
        DurationError::Overflow {
            input: "18446744073709551615m".to_owned()
        }
    );
}

#[test]
fn rejects_sum_overflowing_duration() {
    assert_eq!(
        rejected("18446744073709551615s1000ms"),
        DurationError::Overflow {
            input: "18446744073709551615s1000ms".to_owned()
        }
    );
}

#[test]
fn error_messages_name_the_input_and_the_problem() {
    assert_eq!(DurationError::Empty.to_string(), "duration is empty");
    assert_eq!(
        rejected("30").to_string(),
        "duration `30` has no unit; use ms, s, m, h or d, as in \"30s\""
    );
    assert_eq!(
        rejected("5us").to_string(),
        "unknown duration unit `us` in `5us`; use ms, s, m, h or d"
    );
    assert_eq!(
        rejected("1h 30m").to_string(),
        "unexpected character ' ' in duration `1h 30m`; write components such as \"1h30m\" without spaces, signs or fractions"
    );
    assert_eq!(
        rejected("30m1h").to_string(),
        "unit `h` in duration `30m1h` must come before smaller units"
    );
}

#[derive(serde::Deserialize, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
struct Fields {
    #[serde(with = "crate::duration")]
    required: Duration,
    #[serde(default, with = "crate::duration::option")]
    optional: Option<Duration>,
}

#[test]
fn deserializes_a_yaml_string() {
    let fields: Fields = crate::yaml::from_yaml_str("required: 30s\noptional: 1h30m\n").unwrap();
    assert_eq!(
        fields,
        Fields {
            required: Duration::from_secs(30),
            optional: Some(Duration::from_mins(90)),
        }
    );
}

#[test]
fn deserializes_an_absent_optional_duration_as_none() {
    let fields: Fields = crate::yaml::from_yaml_str("required: 30s\n").unwrap();
    assert_eq!(fields.optional, None);
}

#[test]
fn deserialization_reports_the_reason_with_location() {
    let error = crate::yaml::from_yaml_str::<Fields>("required: 30s\noptional: 5us\n").unwrap_err();
    assert!(error.message().contains("expected a duration"), "{error}");
    assert!(
        error
            .message()
            .contains("unknown duration unit `us` in `5us`"),
        "{error}"
    );
    assert_eq!(error.location().map(|l| l.line), Some(2), "{error}");
}

#[test]
fn deserialization_rejects_a_yaml_integer() {
    let error = crate::yaml::from_yaml_str::<Fields>("required: 30\n").unwrap_err();
    assert!(error.message().contains("a duration"), "{error}");
    assert_eq!(error.location().map(|l| l.line), Some(1), "{error}");
}

#[test]
fn formats_zero_as_zero_seconds() {
    assert_eq!(format_duration(Duration::ZERO), Ok("0s".to_owned()));
}

#[test]
fn formats_each_unit() {
    assert_eq!(
        format_duration(Duration::from_millis(250)),
        Ok("250ms".to_owned())
    );
    assert_eq!(
        format_duration(Duration::from_secs(30)),
        Ok("30s".to_owned())
    );
    assert_eq!(
        format_duration(Duration::from_mins(15)),
        Ok("15m".to_owned())
    );
    assert_eq!(
        format_duration(Duration::from_hours(4)),
        Ok("4h".to_owned())
    );
    assert_eq!(
        format_duration(Duration::from_hours(168)),
        Ok("7d".to_owned())
    );
}

#[test]
fn formats_with_the_largest_units_and_omits_zero_components() {
    assert_eq!(
        format_duration(Duration::from_secs(60)),
        Ok("1m".to_owned())
    );
    assert_eq!(
        format_duration(Duration::from_mins(90)),
        Ok("1h30m".to_owned())
    );
    assert_eq!(
        format_duration(Duration::from_hours(25) + Duration::from_secs(1)),
        Ok("1d1h1s".to_owned())
    );
    assert_eq!(
        format_duration(Duration::from_millis(1500)),
        Ok("1s500ms".to_owned())
    );
}

#[test]
fn formats_the_largest_duration_with_millisecond_precision() {
    let largest = Duration::from_secs(u64::MAX) + Duration::from_millis(999);
    assert_eq!(
        format_duration(largest),
        Ok("213503982334601d7h15s999ms".to_owned())
    );
}

#[test]
fn refuses_to_format_a_sub_millisecond_part() {
    let duration = Duration::from_millis(1) + Duration::from_nanos(1);
    assert_eq!(
        format_duration(duration),
        Err(DurationFormatError::SubMillisecond { duration })
    );
    assert_eq!(
        DurationFormatError::SubMillisecond { duration }.to_string(),
        "duration 1.000001ms has a sub-millisecond part, which the duration grammar cannot express"
    );
}

#[test]
fn deserialization_rejects_a_yaml_sequence() {
    let error = crate::yaml::from_yaml_str::<Fields>("required: [30s]\n").unwrap_err();
    assert_eq!(error.message(), "expected string scalar", "{error}");
    assert_eq!(error.location().map(|l| l.line), Some(1), "{error}");
}

const UNITS: [(&str, Duration); 5] = [
    ("d", Duration::from_hours(24)),
    ("h", Duration::from_secs(3_600)),
    ("m", Duration::from_secs(60)),
    ("s", Duration::from_secs(1)),
    ("ms", Duration::from_millis(1)),
];

proptest! {
    #[test]
    fn a_descending_sequence_of_components_parses_to_their_sum(
        counts in prop::array::uniform5(prop::option::of(0_u32..1_000_000)),
    ) {
        prop_assume!(counts.iter().any(Option::is_some));
        let mut input = String::new();
        let mut expected = Duration::ZERO;
        for ((unit, length), count) in UNITS.iter().zip(counts) {
            if let Some(count) = count {
                write!(input, "{count}{unit}").unwrap();
                expected += *length * count;
            }
        }
        prop_assert_eq!(parse_duration(&input), Ok(expected));
    }

    #[test]
    fn a_single_component_parses_or_overflows_exactly_when_it_exceeds_u64_seconds(
        count in any::<u64>(),
        unit_index in 0_usize..UNITS.len(),
    ) {
        let (unit, length) = UNITS[unit_index];
        let input = format!("{count}{unit}");
        let expected = if unit == "ms" {
            Some(Duration::from_millis(count))
        } else {
            count.checked_mul(length.as_secs()).map(Duration::from_secs)
        };
        let parsed = parse_duration(&input);
        if let Some(duration) = expected {
            prop_assert_eq!(parsed, Ok(duration));
        } else {
            prop_assert_eq!(parsed, Err(DurationError::Overflow { input }));
        }
    }

    #[test]
    fn formatting_then_parsing_is_identity(
        seconds in any::<u64>(),
        millis in 0_u64..1_000,
    ) {
        let duration = Duration::from_secs(seconds) + Duration::from_millis(millis);
        let text = format_duration(duration).unwrap();
        prop_assert_eq!(parse_duration(&text), Ok(duration));
    }

    #[test]
    fn formatting_a_parsed_canonical_text_is_identity(
        seconds in any::<u64>(),
        millis in 0_u64..1_000,
    ) {
        let canonical = format_duration(Duration::from_secs(seconds) + Duration::from_millis(millis)).unwrap();
        prop_assert_eq!(format_duration(parse_duration(&canonical).unwrap()), Ok(canonical));
    }
}
