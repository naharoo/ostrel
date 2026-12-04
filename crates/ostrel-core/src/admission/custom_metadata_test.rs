use std::collections::{BTreeMap, HashMap};

use ostrel_config::{ByteSize, MetadataConfig};

use super::*;

fn config() -> MetadataConfig {
    MetadataConfig {
        allowed_prefixes: vec!["x-acme-".to_owned()],
        max_entries: 3,
        max_total_bytes: ByteSize::from_bytes(64),
    }
}

fn entries(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
        .collect()
}

#[test]
fn allow_listed_entries_are_kept_unchanged() {
    let metadata = entries(&[("x-acme-request", "r-1"), ("x-acme-origin", "web")]);

    assert_eq!(
        validate_metadata(&metadata, &config()),
        Ok(CallMetadata {
            entries: HashMap::from([
                ("x-acme-request".to_owned(), "r-1".to_owned()),
                ("x-acme-origin".to_owned(), "web".to_owned()),
            ]),
        })
    );
}

#[test]
fn no_metadata_is_valid() {
    assert_eq!(
        validate_metadata(&BTreeMap::new(), &config()),
        Ok(CallMetadata::default())
    );
}

#[test]
fn entries_up_to_the_maximum_are_accepted_and_one_more_is_rejected() {
    let three = entries(&[("x-acme-a", "1"), ("x-acme-b", "2"), ("x-acme-c", "3")]);
    let four = entries(&[
        ("x-acme-a", "1"),
        ("x-acme-b", "2"),
        ("x-acme-c", "3"),
        ("x-acme-d", "4"),
    ]);

    assert_eq!(
        (
            validate_metadata(&three, &config()),
            validate_metadata(&four, &config())
        ),
        (
            Ok(CallMetadata {
                entries: HashMap::from([
                    ("x-acme-a".to_owned(), "1".to_owned()),
                    ("x-acme-b".to_owned(), "2".to_owned()),
                    ("x-acme-c".to_owned(), "3".to_owned()),
                ]),
            }),
            Err(MetadataViolation::TooManyEntries { count: 4, max: 3 })
        )
    );
}

#[test]
fn an_empty_key_is_rejected() {
    assert_eq!(
        validate_metadata(&entries(&[("", "1")]), &config()),
        Err(MetadataViolation::EmptyKey)
    );
}

#[test]
fn a_key_with_an_uppercase_letter_is_rejected() {
    assert_eq!(
        validate_metadata(&entries(&[("x-acme-Request", "1")]), &config()),
        Err(MetadataViolation::KeyNotLowercase {
            key: "x-acme-Request".to_owned()
        })
    );
}

#[test]
fn a_key_without_an_allowed_prefix_is_rejected() {
    assert_eq!(
        validate_metadata(&entries(&[("x-other-request", "1")]), &config()),
        Err(MetadataViolation::KeyNotAllowed {
            key: "x-other-request".to_owned()
        })
    );
}

#[test]
fn reserved_names_are_rejected_even_when_a_prefix_allows_them() {
    let permissive = MetadataConfig {
        allowed_prefixes: vec![String::new()],
        ..config()
    };
    let reserved = [
        "authorization",
        "ostrel-sdk",
        "grpc-timeout",
        "traceparent",
        "tracestate",
        "baggage",
    ];

    let rejected = reserved.map(|key| validate_metadata(&entries(&[(key, "1")]), &permissive));

    assert_eq!(
        rejected,
        reserved.map(|key| Err(MetadataViolation::ReservedKey {
            key: key.to_owned()
        }))
    );
}

#[test]
fn names_that_only_start_like_a_reserved_name_are_not_reserved() {
    let permissive = MetadataConfig {
        allowed_prefixes: vec![String::new()],
        ..config()
    };

    assert_eq!(
        validate_metadata(&entries(&[("authorization-hint", "1")]), &permissive),
        Ok(CallMetadata {
            entries: HashMap::from([("authorization-hint".to_owned(), "1".to_owned())]),
        })
    );
}

#[test]
fn keys_and_values_up_to_the_total_size_are_accepted_and_one_byte_more_is_rejected() {
    let at_limit = entries(&[("x-acme-a", &"v".repeat(56))]);
    let over_limit = entries(&[("x-acme-a", &"v".repeat(57))]);

    assert_eq!(
        (
            validate_metadata(&at_limit, &config()),
            validate_metadata(&over_limit, &config())
        ),
        (
            Ok(CallMetadata {
                entries: HashMap::from([("x-acme-a".to_owned(), "v".repeat(56))]),
            }),
            Err(MetadataViolation::TooLarge {
                bytes: 65,
                max: ByteSize::from_bytes(64)
            })
        )
    );
}

#[test]
fn the_entry_count_is_checked_before_the_keys() {
    let four_bad = entries(&[("A", "1"), ("B", "2"), ("C", "3"), ("D", "4")]);

    assert_eq!(
        validate_metadata(&four_bad, &config()),
        Err(MetadataViolation::TooManyEntries { count: 4, max: 3 })
    );
}

#[test]
fn every_violation_names_what_is_wrong() {
    let violations = [
        MetadataViolation::TooManyEntries { count: 4, max: 3 },
        MetadataViolation::EmptyKey,
        MetadataViolation::KeyNotLowercase {
            key: "X-Acme".to_owned(),
        },
        MetadataViolation::ReservedKey {
            key: "authorization".to_owned(),
        },
        MetadataViolation::KeyNotAllowed {
            key: "x-other".to_owned(),
        },
        MetadataViolation::TooLarge {
            bytes: 65,
            max: ByteSize::from_bytes(64),
        },
    ]
    .map(|violation| violation.to_string());

    assert_eq!(
        violations,
        [
            "metadata has 4 entries, more than the 3 allowed",
            "a metadata key is empty",
            "metadata key `X-Acme` is not lowercase",
            "metadata key `authorization` is reserved by Ostrel",
            "metadata key `x-other` does not start with an allowed prefix",
            "metadata is 65 bytes, over the limit of 64 bytes",
        ]
        .map(str::to_owned)
    );
}
