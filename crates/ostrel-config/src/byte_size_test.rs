use super::*;

#[test]
fn parses_each_iec_unit() {
    assert_eq!("8KiB".parse(), Ok(ByteSize::from_bytes(8 * 1024)));
    assert_eq!("16MiB".parse(), Ok(ByteSize::from_bytes(16 * 1024 * 1024)));
    assert_eq!(
        "2GiB".parse(),
        Ok(ByteSize::from_bytes(2 * 1024 * 1024 * 1024))
    );
    assert_eq!(
        "1TiB".parse(),
        Ok(ByteSize::from_bytes(1024 * 1024 * 1024 * 1024))
    );
}

#[test]
fn parses_zero_with_a_unit() {
    assert_eq!("0MiB".parse(), Ok(ByteSize::from_bytes(0)));
}

#[test]
fn named_constructors_agree_with_parsing() {
    assert_eq!(ByteSize::from_kib(8), "8KiB".parse().unwrap());
    assert_eq!(ByteSize::from_mib(16), "16MiB".parse().unwrap());
}

#[test]
fn named_constructors_cannot_overflow_at_their_largest_count() {
    assert_eq!(
        ByteSize::from_kib(u32::MAX).bytes(),
        u64::from(u32::MAX) * 1024
    );
    assert_eq!(
        ByteSize::from_mib(u32::MAX).bytes(),
        u64::from(u32::MAX) * 1024 * 1024
    );
}

#[test]
fn rejects_empty_string() {
    assert_eq!("".parse::<ByteSize>(), Err(ByteSizeError::Empty));
}

#[test]
fn rejects_digits_without_unit() {
    assert_eq!(
        "1024".parse::<ByteSize>(),
        Err(ByteSizeError::MissingUnit {
            input: "1024".to_owned()
        })
    );
}

#[test]
fn rejects_unit_without_digits() {
    assert_eq!(
        "MiB".parse::<ByteSize>(),
        Err(ByteSizeError::MissingNumber {
            input: "MiB".to_owned()
        })
    );
}

#[test]
fn rejects_negative_size() {
    assert_eq!(
        "-1MiB".parse::<ByteSize>(),
        Err(ByteSizeError::MissingNumber {
            input: "-1MiB".to_owned()
        })
    );
}

#[test]
fn rejects_si_units() {
    assert_eq!(
        "1MB".parse::<ByteSize>(),
        Err(ByteSizeError::UnknownUnit {
            input: "1MB".to_owned(),
            unit: "MB".to_owned()
        })
    );
}

#[test]
fn rejects_unit_in_wrong_case() {
    assert_eq!(
        "1mib".parse::<ByteSize>(),
        Err(ByteSizeError::UnknownUnit {
            input: "1mib".to_owned(),
            unit: "mib".to_owned()
        })
    );
}

#[test]
fn rejects_plain_byte_suffix() {
    assert_eq!(
        "512B".parse::<ByteSize>(),
        Err(ByteSizeError::UnknownUnit {
            input: "512B".to_owned(),
            unit: "B".to_owned()
        })
    );
}

#[test]
fn rejects_space_between_number_and_unit() {
    assert_eq!(
        "1 MiB".parse::<ByteSize>(),
        Err(ByteSizeError::UnknownUnit {
            input: "1 MiB".to_owned(),
            unit: " MiB".to_owned()
        })
    );
}

#[test]
fn rejects_fractional_size() {
    assert_eq!(
        "1.5MiB".parse::<ByteSize>(),
        Err(ByteSizeError::UnknownUnit {
            input: "1.5MiB".to_owned(),
            unit: ".5MiB".to_owned()
        })
    );
}

#[test]
fn rejects_size_overflowing_u64() {
    assert_eq!(
        "16777216TiB".parse::<ByteSize>(),
        Err(ByteSizeError::Overflow {
            input: "16777216TiB".to_owned()
        })
    );
}

#[test]
fn rejects_number_overflowing_u64_before_scaling() {
    assert_eq!(
        "18446744073709551616KiB".parse::<ByteSize>(),
        Err(ByteSizeError::Overflow {
            input: "18446744073709551616KiB".to_owned()
        })
    );
}

#[test]
fn accepts_largest_representable_size() {
    assert_eq!(
        "16777215TiB".parse(),
        Ok(ByteSize::from_bytes(16_777_215 * (1 << 40)))
    );
}

#[test]
fn deserializes_yaml_integer_as_bytes() {
    let size: ByteSize = crate::yaml::from_yaml_str("1048576").unwrap();
    assert_eq!(size, ByteSize::from_mib(1));
}

#[test]
fn deserializes_yaml_string_with_iec_unit() {
    let size: ByteSize = crate::yaml::from_yaml_str("4MiB").unwrap();
    assert_eq!(size, ByteSize::from_mib(4));
}

#[test]
fn deserialization_rejects_negative_integer() {
    let error = crate::yaml::from_yaml_str::<ByteSize>("-1").unwrap_err();
    assert_eq!(
        error.message(),
        "invalid value: integer `-1`, expected a size in bytes or a string with an IEC unit such as \"16MiB\""
    );
}

#[test]
fn deserialization_rejects_float() {
    let error = crate::yaml::from_yaml_str::<ByteSize>("1.5").unwrap_err();
    assert_eq!(
        error.message(),
        "invalid type: floating point `1.5`, expected a size in bytes or a string with an IEC unit such as \"16MiB\""
    );
}

#[test]
fn deserialization_reports_invalid_string_reason() {
    let error = crate::yaml::from_yaml_str::<ByteSize>("1MB").unwrap_err();
    assert_eq!(
        error.message(),
        "unknown size unit `MB` in `1MB`; use KiB, MiB, GiB or TiB"
    );
}
