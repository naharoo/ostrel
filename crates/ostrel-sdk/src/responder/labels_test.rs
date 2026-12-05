use std::collections::BTreeMap;

use super::*;

fn declared(labels: &[(&str, &str)]) -> Vec<(String, String)> {
    labels
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect()
}

#[test]
fn a_responder_instance_declares_the_labels_it_was_given() {
    let labels = InstanceLabels::declared(declared(&[("zone", "eu-west-1a"), ("version", "4.2")]))
        .expect("two labels are within the bounds");

    assert_eq!(
        labels.as_map(),
        &BTreeMap::from([
            ("version".to_owned(), "4.2".to_owned()),
            ("zone".to_owned(), "eu-west-1a".to_owned()),
        ])
    );
}

#[test]
fn a_responder_instance_declares_no_label_at_all() {
    let labels = InstanceLabels::declared(Vec::new()).expect("no label is within the bounds");

    assert!(labels.as_map().is_empty());
}

#[test]
fn the_most_labels_allowed_are_declared() {
    let many: Vec<(String, String)> = (0..MAX_INSTANCE_LABELS)
        .map(|number| (format!("label-{number}"), number.to_string()))
        .collect();

    let labels = InstanceLabels::declared(many).expect("the bound itself is allowed");

    assert_eq!(labels.as_map().len(), MAX_INSTANCE_LABELS);
}

#[test]
fn one_label_more_than_allowed_is_refused() {
    let too_many: Vec<(String, String)> = (0..=MAX_INSTANCE_LABELS)
        .map(|number| (format!("label-{number}"), number.to_string()))
        .collect();

    let error =
        InstanceLabels::declared(too_many).expect_err("one label over the bound is refused");

    assert_eq!(
        error,
        InstanceLabelsError::TooMany {
            count: MAX_INSTANCE_LABELS + 1
        }
    );
    assert_eq!(
        error.to_string(),
        "a responder instance declares 17 labels, more than the 16 allowed"
    );
}

#[test]
fn a_label_without_a_name_is_refused() {
    let error = InstanceLabels::declared(declared(&[("", "eu-west-1a")]))
        .expect_err("a label with no name names nothing");

    assert_eq!(error, InstanceLabelsError::EmptyName);
    assert_eq!(error.to_string(), "an instance label has no name");
}

#[test]
fn a_label_of_the_most_bytes_allowed_is_declared() {
    let value = "v".repeat(MAX_INSTANCE_LABEL_BYTES - "zone".len());

    let labels = InstanceLabels::declared(declared(&[("zone", &value)]))
        .expect("the bound itself is allowed");

    assert_eq!(labels.as_map()["zone"], value);
}

#[test]
fn a_label_of_one_byte_more_than_allowed_is_refused() {
    let value = "v".repeat(MAX_INSTANCE_LABEL_BYTES - "zone".len() + 1);

    let error = InstanceLabels::declared(declared(&[("zone", &value)]))
        .expect_err("one byte over the bound is refused");

    assert_eq!(
        error,
        InstanceLabelsError::TooLong {
            name: "zone".to_owned(),
            bytes: MAX_INSTANCE_LABEL_BYTES + 1,
        }
    );
    assert_eq!(
        error.to_string(),
        "the instance label `zone` is 257 bytes long, longer than the 256 allowed"
    );
}

#[test]
fn a_label_declared_twice_is_refused() {
    let error =
        InstanceLabels::declared(declared(&[("zone", "eu-west-1a"), ("zone", "eu-west-1b")]))
            .expect_err("a label declared twice has two values");

    assert_eq!(
        error,
        InstanceLabelsError::DeclaredTwice {
            name: "zone".to_owned()
        }
    );
    assert_eq!(
        error.to_string(),
        "the instance label `zone` is declared twice"
    );
}
