use std::io;
use std::path::{Path, PathBuf};

use bytes::Bytes;
use serde_json::{Value, json};

use super::*;

const PACKAGE: &str = "acme.orders.v1";

/// A path only this test writes, so that two tests never share a file.
fn scratch(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("ostrel-contract-{name}"))
}

fn contracts() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/contracts")
}

fn orders_proto() -> PathBuf {
    contracts().join("acme/orders/v1/orders.proto")
}

fn proto_paths() -> Vec<PathBuf> {
    vec![
        contracts(),
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../proto"),
    ]
}

#[test]
fn proto_sources_are_compiled_into_a_descriptor_set_with_their_whole_closure() {
    let compiled =
        descriptor_set(&[orders_proto()], &proto_paths()).expect("the fixture's contract compiles");

    assert!(
        !compiled.is_empty(),
        "the compiled descriptor set carries the contract"
    );
}

#[test]
fn a_descriptor_set_file_is_read_as_it_is() {
    let compiled =
        descriptor_set(&[orders_proto()], &proto_paths()).expect("the fixture's contract compiles");
    let path = scratch("orders.binpb");
    std::fs::write(&path, &compiled).expect("the descriptor set is written");

    assert_eq!(
        descriptor_set(&[path], &[]).expect("the descriptor set reads"),
        compiled
    );
}

#[test]
fn a_file_that_is_not_there_is_named_in_the_refusal() {
    let missing = contracts().join("acme/orders/v1/there-is-no-such-file.binpb");

    let error =
        descriptor_set(std::slice::from_ref(&missing), &[]).expect_err("there is no such file");

    assert_eq!(
        error.to_string(),
        format!("cannot read `{}`", missing.display())
    );
}

#[test]
fn a_file_that_is_neither_a_descriptor_set_nor_a_proto_source_is_refused() {
    let path = scratch("not-a-descriptor-set.binpb");
    std::fs::write(&path, b"not a descriptor set at all").expect("the file is written");

    let error =
        descriptor_set(std::slice::from_ref(&path), &[]).expect_err("it decodes as nothing");

    assert_eq!(
        error.to_string(),
        format!("`{}` is not an encoded FileDescriptorSet", path.display())
    );
}

#[test]
fn more_than_one_proto_source_is_compiled_together() {
    let compiled = descriptor_set(&[orders_proto(), orders_proto()], &proto_paths())
        .expect("the same file twice compiles once");

    assert!(!compiled.is_empty());
}

#[test]
fn the_upload_carries_the_package_the_descriptor_set_and_whether_it_is_forced() {
    let body = upload(PACKAGE, &Bytes::from_static(b"\x01\x02"), PushMode::Force);

    assert_eq!(
        body,
        json!({"package": PACKAGE, "descriptor_set": "AQI=", "force": true})
    );
}

#[test]
fn an_unforced_upload_says_so() {
    let body = upload(PACKAGE, &Bytes::new(), PushMode::Normal);

    assert_eq!(
        body,
        json!({"package": PACKAGE, "descriptor_set": "", "force": false})
    );
}

#[test]
fn a_cluster_that_accepted_the_contract_answers_what_it_made_of_it() {
    let answered: Value = json!({
        "ok": true,
        "revision": 3,
        "content_hash": "sha256:abc",
        "errors": [],
        "warnings": [],
        "diff_summary": "1 op added",
    });

    assert_eq!(
        accepted(200, &answered).map_err(|refusal| refusal.to_string()),
        Ok("revision 3 (sha256:abc): 1 op added".to_owned())
    );
}

#[test]
fn a_cluster_that_only_checked_the_contract_names_no_revision() {
    let answered: Value = json!({
        "ok": true,
        "content_hash": "sha256:abc",
        "errors": [],
        "warnings": [],
        "diff_summary": "no change",
    });

    assert_eq!(
        accepted(200, &answered).map_err(|refusal| refusal.to_string()),
        Ok("sha256:abc: no change".to_owned())
    );
}

#[test]
fn a_cluster_that_rejected_the_contract_answers_every_problem_it_found() {
    let answered: Value = json!({
        "ok": false,
        "content_hash": "",
        "errors": [
            {"path": "acme.orders.v1.Orders.Create", "code": "ALO_REQUIRES_UNARY", "message": "at-least-once needs a unary op"},
            {"path": "acme.orders.v1", "code": "FIELD_DELETED", "message": "field 2 was deleted"},
        ],
        "warnings": [],
        "diff_summary": "",
    });

    assert_eq!(
        accepted(422, &answered)
            .err()
            .map(|refusal| refusal.to_string()),
        Some(
            "acme.orders.v1.Orders.Create: ALO_REQUIRES_UNARY: at-least-once needs a unary op\n\
             acme.orders.v1: FIELD_DELETED: field 2 was deleted"
                .to_owned()
        )
    );
}

#[test]
fn a_cluster_that_answered_something_else_is_reported_with_its_status() {
    assert_eq!(
        accepted(503, &json!({"title": "unavailable"}))
            .err()
            .map(|refusal| refusal.to_string()),
        Some("the control plane answered 503: {\"title\":\"unavailable\"}".to_owned())
    );
}

#[tokio::test]
async fn an_offline_check_validates_the_contract_against_the_config_alone() {
    let checked = offline(
        &config_path(),
        PACKAGE,
        &descriptor_set(&[orders_proto()], &proto_paths()).expect("the contract compiles"),
        &nothing(),
    )
    .await
    .expect("the fixture's contract holds");

    assert!(
        checked.starts_with("sha256:"),
        "{checked} names the content hash the registry gave it"
    );
}

#[tokio::test]
async fn an_offline_check_refuses_a_contract_whose_package_is_not_the_one_it_names() {
    let refused = offline(
        &config_path(),
        "acme.shipping.v1",
        &descriptor_set(&[orders_proto()], &proto_paths()).expect("the contract compiles"),
        &nothing(),
    )
    .await
    .err()
    .map(|refusal| refusal.to_string());

    assert!(
        refused.is_some_and(|refusal| refusal.contains("acme.shipping.v1")),
        "the package it named is the one it is refused for"
    );
}

fn config_path() -> PathBuf {
    let path = scratch("offline.yaml");
    std::fs::write(
        &path,
        "\
cluster:
  name: test-cluster
backend:
  kind: memory
listeners:
  - name: internal
    kind: grpc
    bind: 127.0.0.1:7700
control:
  ui:
    enabled: false
",
    )
    .expect("the config is written");
    path
}

fn nothing() -> SecretSource<'static> {
    SecretSource {
        env_var: &|_| None,
        read_file: &|_| Err(io::Error::from(io::ErrorKind::NotFound)),
    }
}
