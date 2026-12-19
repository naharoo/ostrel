use std::ffi::OsString;
use std::num::NonZeroU32;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use bytes::Bytes;
use ostrel_backend::types::{AuditFilter, Page};
use ostrel_backend::{Backend, Clock, ManualClock};
use ostrel_backend_memory::MemoryBackend;
use ostrel_config::{ClusterConfig, SecretSource};
use ostrel_core::audit::AuditLog;
use ostrel_core::metrics::{BuildInfo, Metrics};
use ostrel_core::node_clock::NodeClock;
use ostrel_core::payload_seal::Place;
use ostrel_crypto::{Envelope, Purpose};
use ostrel_gateway_proto::identifiers::{NodeId, Ts};
use serde_json::json;

use super::*;

const PLAINTEXT: &[u8] = b"the marker of a protected field";

fn config(provider: &str) -> ClusterConfig {
    let encryption = match provider {
        "static" => "    provider: static\n    static:\n      keys_env: OSTREL_TEST_KEYS\n",
        "static-from-file" => "    provider: static\n    static:\n      keys_file: /nowhere\n",
        _ => "    provider: none\n",
    };
    ClusterConfig::from_yaml(&format!(
        "cluster:\n  name: test\nbackend:\n  kind: memory\nlisteners:\n  - name: internal\n    kind: grpc\n    bind: 0.0.0.0:7700\ncrypto:\n  payload_encryption:\n{encryption}"
    ))
    .expect("the test config parses")
}

fn document(keys: &[(&str, &str, u8)]) -> OsString {
    let keys: Vec<_> = keys
        .iter()
        .map(|(id, status, byte)| json!({"id": id, "status": status, "key": BASE64.encode([*byte; 32])}))
        .collect();
    OsString::from(json!({ "keys": keys }).to_string())
}

struct Node {
    backend: &'static MemoryBackend,
    clock: &'static NodeClock,
    audit: Arc<AuditLog>,
    metrics: Arc<Metrics>,
}

async fn node() -> Node {
    let clock = Arc::new(ManualClock::new(
        Ts::try_from(1_767_225_600_000_000).expect("a time"),
    ));
    let backend: &'static MemoryBackend = Box::leak(Box::new(MemoryBackend::new(
        Arc::clone(&clock) as Arc<dyn Clock>,
    )));
    let node_clock: &'static NodeClock = Box::leak(Box::new(
        NodeClock::sync(clock as Arc<dyn Clock>, backend)
            .await
            .expect("synced"),
    ));
    let audit = Arc::new(crate::node::audit_log::audit_log(
        &config("none"),
        backend,
        node_clock,
    ));
    Node {
        backend,
        clock: node_clock,
        metrics: Arc::new(Metrics::new(
            NodeId::generate(),
            true,
            &BuildInfo {
                version: "test",
                protocol: "test",
            },
        )),
        audit,
    }
}

fn place() -> Place<'static> {
    Place {
        call_id: "c_1",
        op_id: "acme.orders.v1/Create",
        tenant: "acme",
        purpose: Purpose::Request,
        seq: 0,
    }
}

#[tokio::test]
async fn without_a_provider_there_is_no_seal_and_the_bytes_stored_are_the_plaintext() {
    let node = node().await;
    let secrets = SecretSource {
        env_var: &|_| None,
        read_file: &|_| unreachable!("no key file is read"),
    };
    let seal = payload_seal(
        &config("none"),
        &secrets,
        node.backend,
        node.clock,
        Arc::clone(&node.audit),
        &node.metrics,
    )
    .await
    .expect("no seal is built");
    assert!(!seal.is_enabled());
    let stored = seal
        .seal(true, &place(), Bytes::from_static(PLAINTEXT))
        .await
        .expect("passes");
    assert_eq!(stored, Bytes::from_static(PLAINTEXT));
}

#[tokio::test]
async fn with_the_static_provider_the_seal_envelopes_what_the_backend_then_holds_a_dek_for() {
    let node = node().await;
    let keys = document(&[("pk-1", "active", 3)]);
    let secrets = SecretSource {
        env_var: &|_| Some(keys.clone()),
        read_file: &|_| unreachable!("keys come from the environment"),
    };
    let seal = payload_seal(
        &config("static"),
        &secrets,
        node.backend,
        node.clock,
        Arc::clone(&node.audit),
        &node.metrics,
    )
    .await
    .expect("a seal is built");
    assert!(seal.is_enabled());
    let stored = seal
        .seal(true, &place(), Bytes::from_static(PLAINTEXT))
        .await
        .expect("sealed");
    assert!(!stored.windows(PLAINTEXT.len()).any(|w| w == PLAINTEXT));
    let dek_id = Envelope::parse(&stored)
        .expect("an envelope")
        .dek_id()
        .to_owned();
    let held = node
        .backend
        .dek(&dek_id.parse().expect("a DEK id"))
        .await
        .expect("read")
        .expect("stored before use");
    assert_eq!(held.dek_id, dek_id);
    assert_eq!(
        held.created_at_unix_us,
        node.clock.backend_now().expect("a time").unix_micros()
    );
    let opened = seal.open(true, &place(), stored).await.expect("opens");
    assert_eq!(opened, Bytes::from_static(PLAINTEXT));
}

#[tokio::test]
async fn a_created_dek_is_audited_as_crypto_dek_created_with_its_id_and_scope() {
    let node = node().await;
    let keys = document(&[("pk-1", "active", 3)]);
    let secrets = SecretSource {
        env_var: &|_| Some(keys.clone()),
        read_file: &|_| unreachable!("keys come from the environment"),
    };
    let stored_audit = Arc::new(crate::node::audit_log::audit_log(
        &ClusterConfig::from_yaml("cluster:\n  name: test\nbackend:\n  kind: memory\nlisteners:\n  - name: internal\n    kind: grpc\n    bind: 0.0.0.0:7700\naudit:\n  store_in_backend: true\n").expect("parses"),
        node.backend,
        node.clock,
    ));
    let seal = payload_seal(
        &config("static"),
        &secrets,
        node.backend,
        node.clock,
        Arc::clone(&stored_audit),
        &node.metrics,
    )
    .await
    .expect("a seal");
    let stored = seal
        .seal(true, &place(), Bytes::from_static(PLAINTEXT))
        .await
        .expect("sealed");
    stored_audit.finish(std::future::pending()).await;
    let dek_id = Envelope::parse(&stored)
        .expect("an envelope")
        .dek_id()
        .to_owned();
    let page = node
        .backend
        .audit(
            AuditFilter::default(),
            Page {
                after: None,
                limit: NonZeroU32::new(10).expect("non-zero"),
            },
        )
        .await
        .expect("read");
    let created: Vec<_> = page
        .items
        .iter()
        .filter(|event| event.action == "crypto.dek_created")
        .collect();
    assert_eq!(created.len(), 1);
    assert_eq!(created[0].target, dek_id);
}

#[test]
fn an_unreadable_or_invalid_key_document_stops_the_start_naming_the_cause() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("a runtime");
    rt.block_on(async {
        let node = node().await;
        let unreadable = SecretSource {
            env_var: &|_| None,
            read_file: &|_| Err(std::io::Error::from(std::io::ErrorKind::NotFound)),
        };
        let missing = payload_seal(
            &config("static-from-file"),
            &unreadable,
            node.backend,
            node.clock,
            Arc::clone(&node.audit),
            &node.metrics,
        )
        .await;
        assert!(
            matches!(missing, Err(PayloadSealUnavailable::Keys(_))),
            "{missing:?}"
        );
        let garbage = OsString::from("not a key document");
        let invalid = SecretSource {
            env_var: &|_| Some(garbage.clone()),
            read_file: &|_| unreachable!("no file"),
        };
        let refused = payload_seal(
            &config("static"),
            &invalid,
            node.backend,
            node.clock,
            Arc::clone(&node.audit),
            &node.metrics,
        )
        .await;
        assert!(
            matches!(refused, Err(PayloadSealUnavailable::KeyDocument(_))),
            "{refused:?}"
        );
    });
}

fn kms_config(section: &str) -> ClusterConfig {
    ClusterConfig::from_yaml(&format!(
        "cluster:\n  name: test\nbackend:\n  kind: memory\nlisteners:\n  - name: internal\n    kind: grpc\n    bind: 0.0.0.0:7700\ncrypto:\n  payload_encryption:\n    provider: aws-kms\n{section}"
    ))
    .expect("the test config parses")
}

const KMS_SECTION: &str =
    "    aws_kms:\n      key_id: alias/ostrel\n      region: eu-west-1\n      dek_scope: tenant\n";

#[cfg(not(feature = "aws-kms"))]
#[tokio::test]
async fn a_node_without_the_aws_kms_feature_refuses_to_start_on_an_aws_kms_config_and_names_the_feature()
 {
    let node = node().await;
    let secrets = SecretSource {
        env_var: &|_| None,
        read_file: &|_| unreachable!("no key file is read"),
    };

    let refused = payload_seal(
        &kms_config(KMS_SECTION),
        &secrets,
        node.backend,
        node.clock,
        Arc::clone(&node.audit),
        &node.metrics,
    )
    .await;

    let Err(refusal) = refused else {
        panic!("a node built without aws-kms served aws-kms");
    };
    assert!(matches!(refusal, PayloadSealUnavailable::AwsKmsNotBuilt));
    assert_eq!(
        refusal.to_string(),
        "crypto.payload_encryption.provider is aws-kms, which needs a binary built with the aws-kms feature"
    );
}

#[cfg(feature = "aws-kms")]
#[tokio::test]
async fn a_node_built_with_aws_kms_serves_it_with_the_scope_the_config_names() {
    let node = node().await;
    let secrets = SecretSource {
        env_var: &|_| None,
        read_file: &|_| unreachable!("no key file is read"),
    };

    let seal = payload_seal(
        &kms_config(KMS_SECTION),
        &secrets,
        node.backend,
        node.clock,
        Arc::clone(&node.audit),
        &node.metrics,
    )
    .await
    .expect("a seal");

    assert!(seal.is_enabled());
    assert_eq!(seal.granularity(), Some(ostrel_config::DekScope::Tenant));
}

#[cfg(feature = "aws-kms")]
#[tokio::test]
async fn an_aws_kms_provider_with_no_aws_kms_section_is_refused_naming_the_section() {
    let node = node().await;
    let secrets = SecretSource {
        env_var: &|_| None,
        read_file: &|_| unreachable!("no key file is read"),
    };

    let refused = payload_seal(
        &kms_config(""),
        &secrets,
        node.backend,
        node.clock,
        Arc::clone(&node.audit),
        &node.metrics,
    )
    .await;

    let Err(refusal) = refused else {
        panic!("a seal was built without a section");
    };
    assert!(matches!(
        refusal,
        PayloadSealUnavailable::AwsKmsSectionMissing
    ));
    assert_eq!(
        refusal.to_string(),
        "crypto.payload_encryption.provider is aws-kms but there is no aws_kms section"
    );
}

#[cfg(feature = "aws-kms")]
#[test]
fn every_request_a_provider_reports_is_counted_by_its_operation_and_outcome() {
    use ostrel_crypto::{KmsOperation, KmsOutcome, KmsRequest};

    let metrics = Arc::new(Metrics::new(
        NodeId::generate(),
        true,
        &BuildInfo {
            version: "test",
            protocol: "test",
        },
    ));
    let sink = kms_request_sink(Arc::clone(&metrics));

    sink(KmsRequest {
        operation: KmsOperation::Decrypt,
        outcome: KmsOutcome::Refused,
    });
    sink(KmsRequest {
        operation: KmsOperation::GenerateDataKey,
        outcome: KmsOutcome::Ok,
    });

    let rendered = metrics.render();
    let counted = |operation: &str, outcome: &str| {
        rendered.lines().any(|line| {
            line.starts_with("ostrel_kms_requests_total{")
                && line.contains(&format!("operation=\"{operation}\""))
                && line.contains(&format!("outcome=\"{outcome}\""))
                && line.ends_with(" 1")
        })
    };
    assert!(counted("decrypt", "refused"), "{rendered}");
    assert!(counted("generate_data_key", "ok"), "{rendered}");
}
