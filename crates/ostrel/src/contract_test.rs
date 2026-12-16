use std::io;
use std::path::{Path, PathBuf};

use bytes::Bytes;
use serde_json::{Value, json};

use super::*;
use crate::token::Token;

const PACKAGE: &str = "acme.orders.v1";

/// A directory only one test writes in, removed when the test ends, so that concurrent runs of the suite
/// never share a file.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let directory =
            std::env::temp_dir().join(format!("ostrel-contract-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&directory).expect("the scratch directory is created");
        Self(directory)
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).expect("the scratch directory is removed");
    }
}

fn contracts() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/contracts")
}

fn warned_proto() -> PathBuf {
    contracts().join("acme/warned/v1/warned.proto")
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
    let scratch = Scratch::new();
    let path = scratch.file("orders.binpb");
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
    let scratch = Scratch::new();
    let path = scratch.file("not-a-descriptor-set.binpb");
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
        Ok(ContractAcceptance {
            content_hash: "sha256:abc".to_owned(),
            revision: Some(3),
            diff_summary: "1 op added".to_owned(),
            warnings: vec![],
        })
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
        Ok(ContractAcceptance {
            content_hash: "sha256:abc".to_owned(),
            revision: None,
            diff_summary: "no change".to_owned(),
            warnings: vec![],
        })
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

fn refusal_of(status: u16, answered: &Value) -> Option<String> {
    accepted(status, answered)
        .err()
        .map(|refusal| refusal.to_string())
}

#[test]
fn an_answer_that_says_not_ok_without_a_problem_to_report_is_unexpected_whatever_its_status() {
    let answered =
        json!({"ok": false, "content_hash": "sha256:abc", "errors": [], "diff_summary": "x"});

    assert_eq!(
        refusal_of(200, &answered),
        Some(format!("the control plane answered 200: {answered}"))
    );
}

#[test]
fn an_answer_that_says_not_ok_with_problems_reports_them_even_on_a_success_status() {
    let answered = json!({
        "ok": false,
        "errors": [{"path": "acme.orders.v1", "code": "FIELD_DELETED", "message": "field 2 was deleted"}],
    });

    assert_eq!(
        refusal_of(200, &answered),
        Some("acme.orders.v1: FIELD_DELETED: field 2 was deleted".to_owned())
    );
}

#[test]
fn an_answer_with_an_error_status_is_unexpected_even_when_it_says_ok() {
    let answered = json!({"ok": true, "content_hash": "sha256:abc", "diff_summary": "no change"});

    assert_eq!(
        refusal_of(502, &answered),
        Some(format!("the control plane answered 502: {answered}"))
    );
}

#[test]
fn an_answer_without_the_ok_it_is_judged_by_is_unexpected() {
    let answered = json!({"content_hash": "sha256:abc", "diff_summary": "no change"});

    assert_eq!(
        refusal_of(200, &answered),
        Some(format!("the control plane answered 200: {answered}"))
    );
}

#[test]
fn an_ok_answer_without_a_content_hash_is_unexpected() {
    let answered = json!({"ok": true, "diff_summary": "no change"});

    assert_eq!(
        refusal_of(200, &answered),
        Some(format!("the control plane answered 200: {answered}"))
    );
}

#[test]
fn an_ok_answer_with_an_empty_content_hash_is_unexpected() {
    let answered = json!({"ok": true, "content_hash": "", "diff_summary": "no change"});

    assert_eq!(
        refusal_of(200, &answered),
        Some(format!("the control plane answered 200: {answered}"))
    );
}

#[test]
fn the_warnings_of_an_accepted_contract_are_answered_one_per_line_apart_from_the_summary() {
    let answered = json!({
        "ok": true,
        "content_hash": "sha256:abc",
        "warnings": [
            {"path": "acme.orders.v1.Orders/Create#ostrel.op.max_redeliveries", "code": "REDELIVERIES_ALO_ONLY", "message": "ignored"},
            {"path": "acme.orders.v1.M.id", "code": "string.prefix", "message": "ignored"},
        ],
        "diff_summary": "first revision",
    });

    assert_eq!(
        accepted(200, &answered).map_err(|refusal| refusal.to_string()),
        Ok(ContractAcceptance {
            content_hash: "sha256:abc".to_owned(),
            revision: None,
            diff_summary: "first revision".to_owned(),
            warnings: vec![
                "warning: acme.orders.v1.Orders/Create#ostrel.op.max_redeliveries: REDELIVERIES_ALO_ONLY: ignored".to_owned(),
                "warning: acme.orders.v1.M.id: string.prefix: ignored".to_owned(),
            ],
        })
    );
}

#[tokio::test]
async fn a_cluster_that_answers_not_ok_with_a_success_status_is_refused_through_the_wire() {
    let answered = json!({"ok": false, "content_hash": "", "errors": [], "warnings": []});
    let reply = answered.clone();
    let app = axum::Router::new().route(
        CONTRACT_CHECK_PATH,
        axum::routing::post(move || {
            let reply = reply.clone();
            async move { axum::Json(reply) }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port is bound");
    let url = format!("http://{}", listener.local_addr().expect("a bound address"));
    tokio::spawn(async move { axum::serve(listener, app).await });

    let client = ControlClient::new(&url, Token::new("token".to_owned())).expect("a client");
    let refused = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        through_control(
            &client,
            ContractEndpoint::Check,
            PACKAGE,
            &Bytes::new(),
            PushMode::Normal,
        ),
    )
    .await
    .expect("the cluster answers within the bound")
    .err()
    .map(|refusal| refusal.to_string());

    assert_eq!(
        refused,
        Some(format!("the control plane answered 200: {answered}"))
    );
}

#[test]
fn two_descriptor_sets_are_refused_as_such() {
    let scratch = Scratch::new();
    let compiled =
        descriptor_set(&[orders_proto()], &proto_paths()).expect("the fixture's contract compiles");
    let (one, other) = (scratch.file("one.binpb"), scratch.file("other.binpb"));
    std::fs::write(&one, &compiled).expect("the descriptor set is written");
    std::fs::write(&other, &compiled).expect("the descriptor set is written");

    let error = descriptor_set(&[one, other], &[]).expect_err("only one set is read");

    assert_eq!(
        error.to_string(),
        "a contract is read from one descriptor set, not from several"
    );
}

#[test]
fn a_descriptor_set_beside_proto_sources_is_refused_as_a_mix() {
    let scratch = Scratch::new();
    let compiled =
        descriptor_set(&[orders_proto()], &proto_paths()).expect("the fixture's contract compiles");
    let set = scratch.file("orders.binpb");
    std::fs::write(&set, &compiled).expect("the descriptor set is written");

    let error = descriptor_set(&[set, orders_proto()], &proto_paths())
        .expect_err("sources and a set do not mix");

    assert_eq!(
        error.to_string(),
        "a contract is read from `.proto` sources or from descriptor sets, never from both"
    );
}

#[test]
fn an_empty_descriptor_set_file_is_refused_where_it_is_read() {
    let scratch = Scratch::new();
    let path = scratch.file("empty.binpb");
    std::fs::write(&path, b"").expect("the file is written");

    let error = descriptor_set(std::slice::from_ref(&path), &[]).expect_err("it holds no file");

    assert_eq!(
        error.to_string(),
        format!("`{}` is a descriptor set without any file", path.display())
    );
}

#[test]
fn no_file_at_all_is_refused() {
    let error = descriptor_set(&[], &[]).expect_err("there is nothing to read");

    assert_eq!(error.to_string(), "no contract file was given");
}

#[tokio::test]
async fn the_warnings_of_an_offline_check_are_answered_apart_from_its_summary() {
    let scratch = Scratch::new();
    let compiled =
        descriptor_set(&[warned_proto()], &proto_paths()).expect("the contract compiles");

    let answered = offline(
        &config_path(&scratch),
        "acme.warned.v1",
        &compiled,
        &nothing(),
    )
    .await
    .expect("a warned contract still holds");

    assert_eq!(
        answered.warnings,
        vec![
            "warning: acme.warned.v1.Orders/Create#ostrel.op.max_redeliveries: REDELIVERIES_ALO_ONLY: `max_redeliveries` is ignored with `AT_MOST_ONCE` delivery".to_owned()
        ]
    );
    assert!(
        answered.content_hash.starts_with("sha256:"),
        "{}",
        answered.content_hash
    );
}

const NO_CLUSTER: &str = "a contract is checked against a cluster with --server or OSTREL_CONTROL_URL, or against the config alone with --offline";

fn url_from_environment(name: &str) -> Option<std::ffi::OsString> {
    (name == "OSTREL_CONTROL_URL").then(|| std::ffi::OsString::from("http://from-env:1"))
}

#[test]
fn a_cluster_url_is_required_to_reach_a_cluster() {
    assert_eq!(
        control_url(None, &|_| None).map_err(|refusal| refusal.to_string()),
        Err(NO_CLUSTER.to_owned())
    );
}

#[test]
fn an_empty_cluster_url_is_no_cluster_url() {
    assert_eq!(
        control_url(Some(""), &|_| Some(std::ffi::OsString::new()))
            .map_err(|refusal| refusal.to_string()),
        Err(NO_CLUSTER.to_owned())
    );
}

#[test]
fn the_cluster_url_is_read_from_the_environment_when_no_flag_gives_one() {
    assert_eq!(
        control_url(None, &url_from_environment).map_err(|refusal| refusal.to_string()),
        Ok("http://from-env:1".to_owned())
    );
}

#[test]
fn the_server_flag_wins_over_the_environment() {
    assert_eq!(
        control_url(Some("http://flag:2"), &url_from_environment)
            .map_err(|refusal| refusal.to_string()),
        Ok("http://flag:2".to_owned())
    );
}

#[tokio::test]
async fn an_offline_check_validates_the_contract_against_the_config_alone() {
    let scratch = Scratch::new();
    let checked = offline(
        &config_path(&scratch),
        PACKAGE,
        &descriptor_set(&[orders_proto()], &proto_paths()).expect("the contract compiles"),
        &nothing(),
    )
    .await
    .expect("the fixture's contract holds");

    assert!(
        checked.content_hash.starts_with("sha256:"),
        "{} names the content hash the registry gave it",
        checked.content_hash
    );
    assert_eq!(checked.revision, None);
    assert_eq!(checked.warnings, Vec::<String>::new());
}

#[tokio::test]
async fn an_offline_check_refuses_a_contract_whose_package_is_not_the_one_it_names() {
    let scratch = Scratch::new();
    let refused = offline(
        &config_path(&scratch),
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

fn config_path(scratch: &Scratch) -> PathBuf {
    config_path_with(scratch, "")
}

/// The config of [`config_path`] with `extra` sections after it.
fn config_path_with(scratch: &Scratch, extra: &str) -> PathBuf {
    let path = scratch.file("offline.yaml");
    std::fs::write(
        &path,
        format!(
            "\
cluster:
  name: test-cluster
backend:
  kind: memory
listeners:
  - name: internal
    kind: grpc
    bind: 127.0.0.1:7700
    require_client_auth: false
auth:
  user:
    issuers:
      - name: corp
        issuer: https://idp.acme.com
        audiences: [ostrel-api]
{extra}"
        ),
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

#[test]
fn an_acceptance_that_wrote_a_revision_is_printed_with_its_number() {
    let acceptance = ContractAcceptance {
        content_hash: "sha256:abc".to_owned(),
        revision: Some(3),
        diff_summary: "1 op added".to_owned(),
        warnings: vec!["warning: a: B: c".to_owned()],
    };

    assert_eq!(
        acceptance.into_answer(),
        ContractAnswer {
            line: "revision 3 (sha256:abc): 1 op added".to_owned(),
            warnings: vec!["warning: a: B: c".to_owned()],
        }
    );
}

#[test]
fn an_acceptance_that_only_checked_is_printed_with_its_hash_alone() {
    let acceptance = ContractAcceptance {
        content_hash: "sha256:abc".to_owned(),
        revision: None,
        diff_summary: "no change".to_owned(),
        warnings: vec![],
    };

    assert_eq!(
        acceptance.into_answer(),
        ContractAnswer {
            line: "sha256:abc: no change".to_owned(),
            warnings: vec![],
        }
    );
}

fn tokens_proto() -> PathBuf {
    contracts().join("acme/tokens/v1/tokens.proto")
}

const ENCRYPTING: &str = "crypto:\n  payload_encryption:\n    provider: static\n    static:\n      keys_env: OSTREL_TEST_KEYS\n";

async fn offline_warnings(extra_config: &str) -> Vec<String> {
    let scratch = Scratch::new();
    offline(
        &config_path_with(&scratch, extra_config),
        "acme.tokens.v1",
        &descriptor_set(&[tokens_proto()], &proto_paths()).expect("the contract compiles"),
        &nothing(),
    )
    .await
    .expect("the contract holds")
    .warnings
}

fn warnings_coded(warnings: &[String], code: &str) -> Vec<String> {
    warnings
        .iter()
        .filter(|warning| warning.contains(&format!(": {code}: ")))
        .cloned()
        .collect()
}

#[tokio::test]
async fn an_offline_check_of_an_op_that_forwards_its_token_warns_where_the_config_has_no_encryption_provider()
 {
    let warnings = offline_warnings("").await;

    assert_eq!(
        warnings_coded(&warnings, "FORWARD_TOKEN_UNENCRYPTED"),
        [
            "warning: acme.tokens.v1.Tokens/Forward#ostrel.op.forward_token: FORWARD_TOKEN_UNENCRYPTED: `forward_token` keeps the user token of each call unencrypted in the Backend until the call ends, because the cluster has no `crypto.payload_encryption` provider"
        ]
    );
}

#[tokio::test]
async fn an_offline_check_of_an_op_that_forwards_its_token_does_not_warn_where_the_config_has_a_provider()
 {
    let warnings = offline_warnings(ENCRYPTING).await;

    assert_eq!(
        warnings_coded(&warnings, "FORWARD_TOKEN_UNENCRYPTED"),
        Vec::<String>::new()
    );
    assert!(
        !warnings_coded(&warnings, "QUOTA_KEY_ANONYMOUS").is_empty(),
        "the contract was still checked and its other warning raised: {warnings:?}"
    );
}

#[tokio::test]
async fn an_offline_check_reads_the_tenant_the_config_gives_a_caller_nobody_identified() {
    let default_tenancy = offline_warnings("").await;
    let public_tenancy = offline_warnings("tenancy:\n  tenant: \"'public'\"\n").await;

    assert_eq!(
        warnings_coded(&default_tenancy, "QUOTA_KEY_ANONYMOUS").len(),
        1,
        "{default_tenancy:?}"
    );
    assert_eq!(
        warnings_coded(&public_tenancy, "QUOTA_KEY_ANONYMOUS"),
        Vec::<String>::new()
    );
    assert!(
        !warnings_coded(&public_tenancy, "FORWARD_TOKEN_UNENCRYPTED").is_empty(),
        "the other warning is still raised, so the contract was checked: {public_tenancy:?}"
    );
}

#[tokio::test]
async fn an_offline_check_warns_of_no_quota_key_where_the_tenant_of_a_caller_nobody_identified_cannot_be_resolved()
 {
    let warnings = offline_warnings("tenancy:\n  tenant: \"user.subject\"\n").await;

    assert_eq!(
        warnings_coded(&warnings, "QUOTA_KEY_ANONYMOUS"),
        Vec::<String>::new()
    );
    assert!(
        !warnings_coded(&warnings, "FORWARD_TOKEN_UNENCRYPTED").is_empty(),
        "{warnings:?}"
    );
}
