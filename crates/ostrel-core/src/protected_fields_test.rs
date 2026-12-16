use ostrel_crypto::Purpose;

use super::*;

const SPEC: &str = include_str!("../../../docs/spec/27-payload-encryption.md");

fn observed(field: &'static str, plain: &[u8], unsealed: &[u8], sealed: &[u8]) -> Observed {
    Observed {
        field,
        plain: plain.to_vec(),
        unsealed_run: unsealed.to_vec(),
        sealed_run: sealed.to_vec(),
    }
}

fn all_of(via: Via, plain: &[u8], unsealed: &[u8], sealed: &[u8]) -> Vec<Observed> {
    sealed_by(via)
        .into_iter()
        .map(|field| observed(field, plain, unsealed, sealed))
        .collect()
}

#[test]
fn the_fields_are_the_ones_the_spec_lists_as_stored_user_data() {
    let sentence = SPEC
        .lines()
        .find(|line| line.starts_with("Request payloads, "))
        .expect("the spec lists what is stored");
    let list = sentence
        .split(". ")
        .next()
        .expect("the list is the first sentence")
        .replace(" and ", ", ");
    let spec: Vec<&str> = list.split(", ").collect();

    let table: Vec<&str> = FIELDS.iter().filter_map(|field| field.spec_term).collect();

    assert_eq!(table, spec);
}

#[test]
fn every_purpose_of_an_envelope_belongs_to_a_field() {
    let mut claimed: Vec<&str> = FIELDS
        .iter()
        .flat_map(|field| field.purposes.iter().map(|purpose| purpose.name()))
        .collect();
    claimed.sort_unstable();
    claimed.dedup();
    let mut every: Vec<&str> = Purpose::ALL.iter().map(|purpose| purpose.name()).collect();
    every.sort_unstable();

    assert_eq!(claimed, every);
}

#[test]
fn the_fields_still_in_the_clear_are_stream_items_and_custom_metadata_alone() {
    assert_eq!(
        deferred(),
        vec![
            ("stream item", "the stage that seals stream items"),
            ("custom metadata", "the stage that seals custom metadata"),
        ]
    );
}

#[test]
fn a_scenario_that_saw_every_field_sealed_has_no_finding() {
    let seen = all_of(Via::Admission, b"marker", b"..marker..", b"..sealed..");

    assert_eq!(findings(Via::Admission, &seen), Vec::<String>::new());
}

#[test]
fn a_field_that_reached_an_adapter_unsealed_is_a_finding() {
    let mut seen = all_of(Via::Completion, b"marker", b"..marker..", b"..sealed..");
    seen[1].sealed_run = b"..marker..".to_vec();

    assert_eq!(
        findings(Via::Completion, &seen),
        vec!["cached dedup result: reached an adapter unsealed with encryption on".to_owned()]
    );
}

#[test]
fn a_marker_an_adapter_never_saw_without_a_seal_proves_nothing() {
    let mut seen = all_of(Via::Completion, b"marker", b"..marker..", b"..sealed..");
    seen[0].unsealed_run = b"..other..".to_vec();

    assert_eq!(
        findings(Via::Completion, &seen),
        vec!["result: the marker is not in what an adapter is handed without a seal, so the scenario proves nothing".to_owned()]
    );
}

#[test]
fn an_empty_marker_proves_nothing() {
    let mut seen = all_of(Via::Completion, b"marker", b"..marker..", b"..sealed..");
    seen[0].plain = Vec::new();

    assert_eq!(findings(Via::Completion, &seen).len(), 1);
}

#[test]
fn a_scenario_that_leaves_a_field_unobserved_is_a_finding() {
    let mut seen = all_of(Via::Admission, b"marker", b"..marker..", b"..sealed..");
    seen.pop();

    let found = findings(Via::Admission, &seen);

    assert_eq!(found.len(), 1);
    assert!(found[0].starts_with("observed ["), "{found:?}");
}
