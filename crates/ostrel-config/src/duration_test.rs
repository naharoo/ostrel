use std::fmt::Write as _;
use std::time::Duration;

use proptest::prelude::*;

use super::*;

fn rejected(input: &str) -> DurationError {
    parse_duration(input).unwrap_err()
}

#[test]
fn parses_each_unit() {
    assert_eq!(parse_duration("10ms"), Ok(ConfigDuration::from_millis(10)));
    assert_eq!(parse_duration("30s"), Ok(ConfigDuration::from_secs(30)));
    assert_eq!(parse_duration("15m"), Ok(ConfigDuration::from_mins(15)));
    assert_eq!(parse_duration("4h"), Ok(ConfigDuration::from_hours(4)));
    assert_eq!(parse_duration("7d"), Ok(ConfigDuration::from_hours(168)));
}

#[test]
fn parses_zero_with_a_unit() {
    assert_eq!(parse_duration("0s"), Ok(ConfigDuration::ZERO));
    assert_eq!(parse_duration("0ms"), Ok(ConfigDuration::ZERO));
}

#[test]
fn parses_values_that_a_larger_unit_could_express() {
    assert_eq!(parse_duration("60s"), Ok(ConfigDuration::from_mins(1)));
    assert_eq!(
        parse_duration("1500ms"),
        Ok(ConfigDuration::from_millis(1500))
    );
    assert_eq!(parse_duration("48h"), parse_duration("2d"));
}

#[test]
fn parses_leading_zeros() {
    assert_eq!(parse_duration("05s"), Ok(ConfigDuration::from_secs(5)));
}

#[test]
fn parses_components_in_descending_unit_order() {
    assert_eq!(parse_duration("1h30m"), Ok(ConfigDuration::from_mins(90)));
    assert_eq!(
        parse_duration("1d2h3m4s5ms"),
        Ok(ConfigDuration::from_millis(
            ((86_400 + 2 * 3_600 + 3 * 60 + 4) * 1_000) + 5
        ))
    );
    assert_eq!(
        parse_duration("2m500ms"),
        Ok(ConfigDuration::from_millis(120_500))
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
    for (input, character) in [(" 5s", ' '), ("5s ", ' '), ("5s\n", '\n')] {
        assert_eq!(
            rejected(input),
            DurationError::UnexpectedCharacter {
                input: input.to_owned(),
                character
            }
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
        Ok(ConfigDuration::from_millis(u64::MAX))
    );
}

#[test]
fn accepts_largest_count_of_seconds() {
    assert_eq!(
        parse_duration("18446744073709551615s"),
        Ok(ConfigDuration::from_secs(u64::MAX))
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
    required: ConfigDuration,
    #[serde(default)]
    optional: Option<ConfigDuration>,
}

#[test]
fn deserializes_a_yaml_string() {
    let fields: Fields = crate::yaml::from_yaml_str("required: 30s\noptional: 1h30m\n").unwrap();
    assert_eq!(
        fields,
        Fields {
            required: ConfigDuration::from_secs(30),
            optional: Some(ConfigDuration::from_mins(90)),
        }
    );
}

#[test]
fn deserializes_an_absent_optional_duration_as_none() {
    let fields: Fields = crate::yaml::from_yaml_str("required: 30s\n").unwrap();
    assert_eq!(fields.optional, None);
}

#[test]
fn deserializes_a_null_optional_duration_as_none() {
    let fields: Fields = crate::yaml::from_yaml_str("required: 30s\noptional: null\n").unwrap();
    assert_eq!(fields.optional, None);
}

#[test]
fn deserialization_reports_the_reason_with_location() {
    let error = crate::yaml::from_yaml_str::<Fields>("required: 30s\noptional: 5us\n").unwrap_err();
    assert_eq!(
        error.message(),
        "invalid value: string \"5us\", expected a duration such as \"30s\" (unknown duration unit `us` in `5us`; use ms, s, m, h or d)"
    );
    assert_eq!(
        error.message(),
        "invalid value: string \"5us\", expected a duration such as \"30s\" (unknown duration unit `us` in `5us`; use ms, s, m, h or d)"
    );
    assert_eq!(
        error.location(),
        Some(crate::Location { line: 2, column: 1 })
    );
}

#[test]
fn deserialization_rejects_a_yaml_integer() {
    let error = crate::yaml::from_yaml_str::<Fields>("required: 30\n").unwrap_err();
    assert_eq!(
        error.message(),
        "invalid value: string \"30\", expected a duration such as \"30s\" (duration `30` has no unit; use ms, s, m, h or d, as in \"30s\")"
    );
    assert_eq!(
        error.location(),
        Some(crate::Location { line: 1, column: 1 })
    );
}

#[test]
fn deserialization_rejects_a_yaml_sequence() {
    let error = crate::yaml::from_yaml_str::<Fields>("required: [30s]\n").unwrap_err();
    assert_eq!(error.message(), "expected string scalar", "{error}");
    assert_eq!(
        error.location(),
        Some(crate::Location {
            line: 1,
            column: 11
        })
    );
}

#[test]
fn constructors_agree_with_parsing() {
    assert_eq!(
        Ok(ConfigDuration::from_millis(250)),
        parse_duration("250ms")
    );
    assert_eq!(Ok(ConfigDuration::from_secs(30)), parse_duration("30s"));
    assert_eq!(Ok(ConfigDuration::from_mins(15)), parse_duration("15m"));
    assert_eq!(Ok(ConfigDuration::from_hours(4)), parse_duration("4h"));
    assert_eq!(Ok(ConfigDuration::from_days(7)), parse_duration("7d"));
}

#[test]
fn unit_constructors_cannot_overflow_at_their_largest_count() {
    assert_eq!(
        Duration::from(ConfigDuration::from_days(u32::MAX)),
        Duration::from_secs(u64::from(u32::MAX) * 86_400)
    );
    assert_eq!(
        Duration::from(ConfigDuration::from_hours(u32::MAX)),
        Duration::from_secs(u64::from(u32::MAX) * 3_600)
    );
    assert_eq!(
        Duration::from(ConfigDuration::from_mins(u32::MAX)),
        Duration::from_secs(u64::from(u32::MAX) * 60)
    );
    assert_eq!(
        Duration::from(ConfigDuration::from_secs(u64::MAX)),
        Duration::from_secs(u64::MAX)
    );
    assert_eq!(
        Duration::from(ConfigDuration::from_millis(u64::MAX)),
        Duration::from_millis(u64::MAX)
    );
}

#[test]
fn largest_duration_is_the_largest_whole_number_of_milliseconds() {
    assert_eq!(
        Duration::from(ConfigDuration::MAX),
        Duration::from_secs(u64::MAX) + Duration::from_millis(999)
    );
    assert_eq!(
        parse_duration("213503982334601d7h15s999ms"),
        Ok(ConfigDuration::MAX)
    );
}

#[test]
fn converts_to_a_std_duration_exactly() {
    assert_eq!(
        Duration::from(ConfigDuration::from_millis(1_500)),
        Duration::from_millis(1_500)
    );
    assert_eq!(
        ConfigDuration::from_mins(2).as_duration(),
        Duration::from_secs(120)
    );
}

#[test]
fn zero_is_zero_and_nothing_else_is() {
    assert!(ConfigDuration::ZERO.is_zero());
    assert!(!ConfigDuration::from_millis(1).is_zero());
}

#[test]
fn defaults_to_zero() {
    assert_eq!(ConfigDuration::default(), ConfigDuration::ZERO);
}

#[test]
fn orders_by_length() {
    assert!(ConfigDuration::from_millis(999) < ConfigDuration::from_secs(1));
    assert_eq!(ConfigDuration::from_hours(24), ConfigDuration::from_days(1));
}

#[test]
fn checked_mul_multiplies_whole_milliseconds() {
    assert_eq!(
        ConfigDuration::from_millis(3_334).checked_mul(3),
        Some(ConfigDuration::from_millis(10_002))
    );
}

#[test]
fn checked_mul_reports_overflow_as_none() {
    assert_eq!(ConfigDuration::MAX.checked_mul(2), None);
}

#[test]
fn formats_zero_as_zero_seconds() {
    assert_eq!(format_duration(ConfigDuration::ZERO), "0s");
}

#[test]
fn formats_each_unit() {
    assert_eq!(format_duration(ConfigDuration::from_millis(250)), "250ms");
    assert_eq!(format_duration(ConfigDuration::from_secs(30)), "30s");
    assert_eq!(format_duration(ConfigDuration::from_mins(15)), "15m");
    assert_eq!(format_duration(ConfigDuration::from_hours(4)), "4h");
    assert_eq!(format_duration(ConfigDuration::from_days(7)), "7d");
}

#[test]
fn formats_with_the_largest_units_and_omits_zero_components() {
    assert_eq!(format_duration(ConfigDuration::from_secs(60)), "1m");
    assert_eq!(format_duration(ConfigDuration::from_mins(90)), "1h30m");
    assert_eq!(
        format_duration(ConfigDuration::from_secs(25 * 3_600 + 1)),
        "1d1h1s"
    );
    assert_eq!(
        format_duration(ConfigDuration::from_millis(1500)),
        "1s500ms"
    );
}

#[test]
fn formats_the_largest_duration_with_millisecond_precision() {
    assert_eq!(
        format_duration(ConfigDuration::MAX),
        "213503982334601d7h15s999ms"
    );
}

#[test]
fn displays_in_the_canonical_form() {
    assert_eq!(ConfigDuration::from_mins(90).to_string(), "1h30m");
    assert_eq!(ConfigDuration::ZERO.to_string(), "0s");
}

#[test]
fn parses_from_str() {
    assert_eq!("1h30m".parse(), Ok(ConfigDuration::from_mins(90)));
    assert_eq!(
        "1h 30m".parse::<ConfigDuration>(),
        Err(DurationError::UnexpectedCharacter {
            input: "1h 30m".to_owned(),
            character: ' '
        })
    );
}

const UNITS: [(&str, u64); 5] = [
    ("d", 86_400_000),
    ("h", 3_600_000),
    ("m", 60_000),
    ("s", 1_000),
    ("ms", 1),
];

fn whole_milliseconds(seconds: u64, millis: u64) -> ConfigDuration {
    parse_duration(&format!("{seconds}s{millis}ms")).expect("seconds and milliseconds parse")
}

proptest! {
    #[test]
    fn a_descending_sequence_of_components_parses_to_their_sum(
        counts in prop::array::uniform5(prop::option::of(0_u32..1_000_000)),
    ) {
        prop_assume!(counts.iter().any(Option::is_some));
        let mut input = String::new();
        let mut expected = 0_u64;
        for ((unit, length), count) in UNITS.iter().zip(counts) {
            if let Some(count) = count {
                write!(input, "{count}{unit}").unwrap();
                expected += length * u64::from(count);
            }
        }
        prop_assert_eq!(parse_duration(&input), Ok(ConfigDuration::from_millis(expected)));
    }

    #[test]
    fn a_single_component_parses_or_overflows_exactly_when_it_exceeds_u64_seconds(
        count in any::<u64>(),
        unit_index in 0_usize..UNITS.len(),
    ) {
        let (unit, length) = UNITS[unit_index];
        let input = format!("{count}{unit}");
        let expected = if unit == "ms" {
            Some(ConfigDuration::from_millis(count))
        } else {
            count.checked_mul(length / 1_000).map(ConfigDuration::from_secs)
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
        let duration = whole_milliseconds(seconds, millis);
        prop_assert_eq!(parse_duration(&format_duration(duration)), Ok(duration));
    }

    #[test]
    fn formatting_a_parsed_canonical_text_is_identity(
        seconds in any::<u64>(),
        millis in 0_u64..1_000,
    ) {
        let canonical = format_duration(whole_milliseconds(seconds, millis));
        prop_assert_eq!(format_duration(parse_duration(&canonical).unwrap()), canonical);
    }

    #[test]
    fn conversion_keeps_every_millisecond(
        seconds in any::<u64>(),
        millis in 0_u64..1_000,
    ) {
        let duration = whole_milliseconds(seconds, millis);
        prop_assert_eq!(
            Duration::from(duration),
            Duration::from_secs(seconds) + Duration::from_millis(millis)
        );
    }
}
