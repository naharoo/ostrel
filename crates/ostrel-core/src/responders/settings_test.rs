use std::collections::BTreeMap;

use ostrel_config::CapsConfig;

use super::*;

fn caps(max_capacity_per_session: u32) -> CapsConfig {
    CapsConfig {
        max_capacity_per_session,
        ..CapsConfig::default()
    }
}

fn labels(entries: &[(&str, &str)]) -> BTreeMap<String, String> {
    entries
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect()
}

#[test]
fn a_capacity_of_one_is_accepted() {
    let capacity = Capacity::new(1, &caps(16)).expect("one invocation is a capacity");

    assert_eq!(capacity.get(), 1);
}

#[test]
fn a_capacity_of_exactly_the_cap_is_accepted() {
    let capacity = Capacity::new(16, &caps(16)).expect("the cap itself is a capacity");

    assert_eq!(capacity.get(), 16);
}

#[test]
fn a_capacity_one_over_the_cap_is_refused() {
    assert_eq!(
        Capacity::new(17, &caps(16)),
        Err(CapacityError::OverCap {
            capacity: 17,
            max: 16
        })
    );
}

#[test]
fn a_capacity_of_no_invocation_is_refused() {
    assert_eq!(Capacity::new(0, &caps(16)), Err(CapacityError::Zero));
}

#[test]
fn a_capacity_is_refused_whatever_the_cap_when_it_is_zero() {
    assert_eq!(Capacity::new(0, &caps(0)), Err(CapacityError::Zero));
}

#[test]
fn no_instance_label_is_accepted() {
    let parsed = InstanceLabels::new(BTreeMap::new()).expect("no label is a set of labels");

    assert_eq!(parsed.as_map(), &BTreeMap::new());
    assert_eq!(parsed, InstanceLabels::default());
}

#[test]
fn the_instance_labels_a_responder_sends_are_kept_as_they_are() {
    let entries = labels(&[("version", "1.4.2"), ("zone", "eu-west-1a")]);

    let parsed = InstanceLabels::new(entries.clone()).expect("two labels are a set of labels");

    assert_eq!(parsed.as_map(), &entries);
}

#[test]
fn exactly_the_maximum_number_of_instance_labels_is_accepted() {
    let entries: BTreeMap<String, String> = (0..MAX_INSTANCE_LABELS)
        .map(|index| (format!("label-{index}"), "value".to_owned()))
        .collect();

    let parsed = InstanceLabels::new(entries).expect("the maximum is a set of labels");

    assert_eq!(parsed.as_map().len(), MAX_INSTANCE_LABELS);
}

#[test]
fn one_instance_label_over_the_maximum_is_refused() {
    let entries: BTreeMap<String, String> = (0..=MAX_INSTANCE_LABELS)
        .map(|index| (format!("label-{index}"), "value".to_owned()))
        .collect();

    assert_eq!(
        InstanceLabels::new(entries),
        Err(InstanceLabelsError::TooMany {
            count: MAX_INSTANCE_LABELS + 1,
            max: MAX_INSTANCE_LABELS,
        })
    );
}

#[test]
fn an_instance_label_of_exactly_the_maximum_size_is_accepted() {
    let value = "v".repeat(MAX_INSTANCE_LABEL_BYTES - "zone".len());
    let entries = labels(&[("zone", value.as_str())]);

    let parsed = InstanceLabels::new(entries.clone()).expect("the maximum size is a label");

    assert_eq!(parsed.as_map(), &entries);
}

#[test]
fn an_instance_label_one_byte_over_the_maximum_size_is_refused() {
    let value = "v".repeat(MAX_INSTANCE_LABEL_BYTES - "zone".len() + 1);

    assert_eq!(
        InstanceLabels::new(labels(&[("zone", value.as_str())])),
        Err(InstanceLabelsError::LabelTooLong {
            name: "zone".to_owned(),
            bytes: MAX_INSTANCE_LABEL_BYTES + 1,
            max: MAX_INSTANCE_LABEL_BYTES,
        })
    );
}

#[test]
fn an_instance_label_is_measured_in_bytes_not_characters() {
    let value = "é".repeat(MAX_INSTANCE_LABEL_BYTES / 2);

    assert_eq!(
        InstanceLabels::new(labels(&[("", value.as_str())])),
        Err(InstanceLabelsError::EmptyName)
    );
    let value = "é".repeat(MAX_INSTANCE_LABEL_BYTES / 2);
    assert_eq!(
        InstanceLabels::new(labels(&[("zone", value.as_str())])),
        Err(InstanceLabelsError::LabelTooLong {
            name: "zone".to_owned(),
            bytes: MAX_INSTANCE_LABEL_BYTES + "zone".len(),
            max: MAX_INSTANCE_LABEL_BYTES,
        })
    );
}

#[test]
fn an_instance_label_without_a_name_is_refused() {
    assert_eq!(
        InstanceLabels::new(labels(&[("", "eu-west-1a")])),
        Err(InstanceLabelsError::EmptyName)
    );
}
