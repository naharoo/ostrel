use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, PoisonError};

use aws_sdk_kms::config::{BehaviorVersion, Credentials, Region};
use ostrel_backend::types::{DekId, KeyProviderKind, WrappedDek};
use ostrel_config::DekScope as Granularity;
use ostrel_crypto::{
    AwsKmsKeyProvider, AwsKmsSettings, DekScope, KeyProvider, KmsOperation as Called, KmsOutcome,
    KmsRequest, KmsRequestSink, ProviderError, ProviderId,
};

use crate::fake_kms::{FakeKms, KmsOperation};

const NODE_A: &str = "AKIAFAKENODEA";
const NODE_B: &str = "AKIAFAKENODEB";
const ARN_DEFAULT: &str = "arn:aws:kms:fake:000000000000:key/key-default";
const ARN_ACME: &str = "arn:aws:kms:fake:000000000000:key/key-acme";

fn client(kms: &FakeKms, access_key: &str) -> aws_sdk_kms::Client {
    aws_sdk_kms::Client::from_conf(
        aws_sdk_kms::Config::builder()
            .behavior_version(BehaviorVersion::latest())
            .region(Region::new("eu-west-1"))
            .endpoint_url(kms.endpoint())
            .credentials_provider(Credentials::new(access_key, "secret", None, None, "test"))
            .build(),
    )
}

fn settings(tenant_keys: &[(&str, &str)]) -> AwsKmsSettings {
    AwsKmsSettings {
        cluster: "c".to_owned(),
        key_id: "key-default".to_owned(),
        tenant_keys: tenant_keys
            .iter()
            .map(|(tenant, key)| ((*tenant).to_owned(), (*key).to_owned()))
            .collect::<BTreeMap<_, _>>(),
    }
}

#[derive(Clone, Default)]
struct Requests(Arc<Mutex<Vec<KmsRequest>>>);

impl Requests {
    fn sink(&self) -> KmsRequestSink {
        let seen = Arc::clone(&self.0);
        Arc::new(move |request| {
            seen.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(request);
        })
    }

    fn seen(&self) -> Vec<KmsRequest> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

struct Node {
    provider: AwsKmsKeyProvider,
    requests: Requests,
}

fn node(kms: &FakeKms, access_key: &str, tenant_keys: &[(&str, &str)]) -> Node {
    let requests = Requests::default();
    let provider = AwsKmsKeyProvider::new(
        &client(kms, access_key),
        settings(tenant_keys),
        requests.sink(),
    );
    Node { provider, requests }
}

async fn kms_with_keys() -> FakeKms {
    let kms = FakeKms::start().await;
    kms.create_key("key-default");
    kms.create_key("key-acme");
    kms
}

fn request(operation: Called, outcome: KmsOutcome) -> KmsRequest {
    KmsRequest { operation, outcome }
}

fn context(cluster: &str, tenant: &str, op: &str) -> HashMap<String, String> {
    HashMap::from([
        ("ostrel:cluster".to_owned(), cluster.to_owned()),
        ("ostrel:tenant".to_owned(), tenant.to_owned()),
        ("ostrel:op".to_owned(), op.to_owned()),
    ])
}

#[tokio::test]
async fn a_cluster_dek_is_wrapped_by_the_default_key_under_the_cluster_context() {
    let kms = kms_with_keys().await;
    let node = node(&kms, NODE_A, &[]);

    let (plain, wrapped) = node
        .provider
        .new_dek(&DekScope::cluster())
        .await
        .expect("the key is enabled");

    assert_eq!(plain.as_bytes().len(), 32);
    assert!(
        wrapped.dek_id.parse::<DekId>().is_ok(),
        "{}",
        wrapped.dek_id
    );
    assert_eq!(wrapped.provider, KeyProviderKind::AwsKms as i32);
    assert_eq!(wrapped.master_key_id, ARN_DEFAULT);
    assert_eq!(wrapped.encryption_context, context("c", "-", "*"));
    assert_eq!((wrapped.tenant.as_str(), wrapped.op.as_str()), ("-", "*"));
    assert_ne!(wrapped.wrapped_key, Vec::<u8>::new());
    assert_eq!(
        node.requests.seen(),
        vec![request(Called::GenerateDataKey, KmsOutcome::Ok)]
    );
}

#[tokio::test]
async fn the_context_of_a_dek_names_the_tenant_and_the_op_its_scope_keeps() {
    let kms = kms_with_keys().await;
    let node = node(&kms, NODE_A, &[]);

    let (_, per_tenant) = node
        .provider
        .new_dek(&DekScope::of(Granularity::Tenant, "acme", "charge"))
        .await
        .expect("the key is enabled");
    let (_, per_tenant_op) = node
        .provider
        .new_dek(&DekScope::of(Granularity::TenantOp, "acme", "charge"))
        .await
        .expect("the key is enabled");

    assert_eq!(per_tenant.encryption_context, context("c", "acme", "*"));
    assert_eq!(
        per_tenant_op.encryption_context,
        context("c", "acme", "charge")
    );
    assert_eq!(
        (per_tenant_op.tenant.as_str(), per_tenant_op.op.as_str()),
        ("acme", "charge")
    );
}

#[tokio::test]
async fn a_tenant_with_a_key_of_its_own_is_wrapped_by_it_and_another_by_the_default() {
    let kms = kms_with_keys().await;
    let node = node(&kms, NODE_A, &[("acme", "key-acme")]);

    let (_, acme) = node
        .provider
        .new_dek(&DekScope::of(Granularity::Tenant, "acme", "charge"))
        .await
        .expect("the key is enabled");
    let (_, globex) = node
        .provider
        .new_dek(&DekScope::of(Granularity::Tenant, "globex", "charge"))
        .await
        .expect("the key is enabled");

    assert_eq!(acme.master_key_id, ARN_ACME);
    assert_eq!(globex.master_key_id, ARN_DEFAULT);
}

#[tokio::test]
async fn another_node_unwraps_a_dek_a_node_made_and_gets_the_same_key() {
    let kms = kms_with_keys().await;
    let maker = node(&kms, NODE_A, &[("acme", "key-acme")]);
    let reader = node(&kms, NODE_B, &[("acme", "key-acme")]);
    let (plain, wrapped) = maker
        .provider
        .new_dek(&DekScope::of(Granularity::TenantOp, "acme", "charge"))
        .await
        .expect("the key is enabled");

    let opened = reader
        .provider
        .unwrap(&wrapped)
        .await
        .expect("the key is enabled");

    assert_eq!(opened.as_bytes(), plain.as_bytes());
    assert_eq!(
        reader.requests.seen(),
        vec![request(Called::Decrypt, KmsOutcome::Ok)]
    );
    assert_eq!(kms.requests(NODE_A, KmsOperation::GenerateDataKey), 1);
    assert_eq!(kms.requests(NODE_B, KmsOperation::Decrypt), 1);
    assert_eq!(kms.requests(NODE_B, KmsOperation::GenerateDataKey), 0);
}

#[tokio::test]
async fn a_dek_another_provider_wrapped_is_not_sent_to_kms() {
    let kms = kms_with_keys().await;
    let node = node(&kms, NODE_A, &[]);
    let (_, mut wrapped) = node
        .provider
        .new_dek(&DekScope::cluster())
        .await
        .expect("the key is enabled");
    wrapped.provider = KeyProviderKind::Static as i32;

    let failure = node
        .provider
        .unwrap(&wrapped)
        .await
        .expect_err("not its own");

    assert_eq!(
        failure,
        ProviderError::WrongProvider {
            dek_id: wrapped.dek_id.clone(),
            found: KeyProviderKind::Static as i32,
        }
    );
    assert_eq!(kms.total_requests(KmsOperation::Decrypt), 0);
}

#[tokio::test]
async fn a_disabled_key_is_a_refusal_for_a_new_dek_and_for_an_unwrap_and_each_is_counted_refused() {
    let kms = kms_with_keys().await;
    let node = node(&kms, NODE_A, &[]);
    let (_, wrapped) = node
        .provider
        .new_dek(&DekScope::cluster())
        .await
        .expect("the key is enabled");
    kms.disable_key("key-default");

    let made = node
        .provider
        .new_dek(&DekScope::cluster())
        .await
        .expect_err("disabled");
    let opened = node.provider.unwrap(&wrapped).await.expect_err("disabled");

    let refusal = ProviderError::Refused {
        reason: "DisabledException: the key is disabled".to_owned(),
    };
    assert_eq!(made, refusal);
    assert_eq!(opened, refusal);
    assert!(!made.is_transient());
    assert_eq!(
        node.requests.seen(),
        vec![
            request(Called::GenerateDataKey, KmsOutcome::Ok),
            request(Called::GenerateDataKey, KmsOutcome::Refused),
            request(Called::Decrypt, KmsOutcome::Refused),
        ]
    );
}

#[tokio::test]
async fn a_key_that_does_not_exist_is_a_refusal() {
    let kms = FakeKms::start().await;
    let node = node(&kms, NODE_A, &[]);

    let failure = node
        .provider
        .new_dek(&DekScope::cluster())
        .await
        .expect_err("no such key");

    assert_eq!(
        failure,
        ProviderError::Refused {
            reason: "NotFoundException: the key does not exist".to_owned()
        }
    );
}

#[tokio::test]
async fn a_throttled_request_is_unavailable_and_is_sent_once_whatever_the_sdk_would_retry() {
    let kms = kms_with_keys().await;
    let node = node(&kms, NODE_A, &[]);
    kms.throttle_next(1);

    let failure = node
        .provider
        .new_dek(&DekScope::cluster())
        .await
        .expect_err("throttled");

    assert_eq!(
        failure,
        ProviderError::Unavailable {
            reason: "ThrottlingException: the fake is throttling".to_owned()
        }
    );
    assert!(failure.is_transient());
    assert_eq!(kms.requests(NODE_A, KmsOperation::GenerateDataKey), 1);
    assert_eq!(
        node.requests.seen(),
        vec![request(Called::GenerateDataKey, KmsOutcome::Throttled)]
    );
}

#[tokio::test]
async fn each_attempt_after_a_throttle_is_a_request_of_its_own() {
    let kms = kms_with_keys().await;
    let node = node(&kms, NODE_A, &[]);
    kms.throttle_next(2);

    let first = node.provider.new_dek(&DekScope::cluster()).await;
    let second = node.provider.new_dek(&DekScope::cluster()).await;
    let third = node.provider.new_dek(&DekScope::cluster()).await;

    assert!(first.is_err() && second.is_err() && third.is_ok());
    assert_eq!(
        node.requests.seen(),
        vec![
            request(Called::GenerateDataKey, KmsOutcome::Throttled),
            request(Called::GenerateDataKey, KmsOutcome::Throttled),
            request(Called::GenerateDataKey, KmsOutcome::Ok),
        ]
    );
    assert_eq!(kms.requests(NODE_A, KmsOperation::GenerateDataKey), 3);
}

#[tokio::test]
async fn a_connection_that_is_dropped_without_an_answer_is_unavailable() {
    let kms = kms_with_keys().await;
    let node = node(&kms, NODE_A, &[]);
    kms.hang_up_next(1);

    let failure = node
        .provider
        .new_dek(&DekScope::cluster())
        .await
        .expect_err("no answer");

    assert!(failure.is_transient(), "{failure}");
    assert!(
        matches!(failure, ProviderError::Unavailable { .. }),
        "{failure}"
    );
    assert_eq!(kms.requests(NODE_A, KmsOperation::GenerateDataKey), 1);
    assert_eq!(
        node.requests.seen(),
        vec![request(Called::GenerateDataKey, KmsOutcome::Unavailable)]
    );
}

#[tokio::test]
async fn a_wrapped_dek_whose_context_was_changed_does_not_unwrap() {
    let kms = kms_with_keys().await;
    let node = node(&kms, NODE_A, &[]);
    let (_, mut wrapped) = node
        .provider
        .new_dek(&DekScope::of(Granularity::Tenant, "acme", "charge"))
        .await
        .expect("the key is enabled");
    wrapped
        .encryption_context
        .insert("ostrel:tenant".to_owned(), "globex".to_owned());

    let failure = node
        .provider
        .unwrap(&wrapped)
        .await
        .expect_err("another context");

    assert_eq!(
        failure,
        ProviderError::Refused {
            reason: "InvalidCiphertextException: the encryption context does not match".to_owned()
        }
    );
}

#[tokio::test]
async fn a_wrapped_dek_without_a_blob_does_not_unwrap() {
    let kms = kms_with_keys().await;
    let node = node(&kms, NODE_A, &[]);
    let wrapped = WrappedDek {
        dek_id: "d_01900000-0000-7000-8000-000000000000".to_owned(),
        provider: KeyProviderKind::AwsKms as i32,
        master_key_id: "key-default".to_owned(),
        wrapped_key: Vec::new(),
        encryption_context: context("c", "-", "*"),
        tenant: "-".to_owned(),
        op: "*".to_owned(),
        created_at_unix_us: 0,
        expires_at_unix_us: 0,
    };

    let failure = node.provider.unwrap(&wrapped).await.expect_err("no blob");

    assert!(
        matches!(failure, ProviderError::Refused { .. }),
        "{failure}"
    );
    assert_eq!(
        node.requests.seen(),
        vec![request(Called::Decrypt, KmsOutcome::Refused)]
    );
}

#[tokio::test]
async fn the_provider_is_the_aws_kms_one_an_envelope_names() {
    let kms = FakeKms::start().await;

    assert_eq!(
        node(&kms, NODE_A, &[]).provider.id(),
        ProviderId::AwsKms.as_u8()
    );
}

#[test]
fn an_outcome_and_an_operation_are_labelled_the_way_the_metric_reads_them() {
    assert_eq!(Called::GenerateDataKey.label(), "generate_data_key");
    assert_eq!(Called::Decrypt.label(), "decrypt");
    assert_eq!(KmsOutcome::Ok.label(), "ok");
    assert_eq!(KmsOutcome::Throttled.label(), "throttled");
    assert_eq!(KmsOutcome::Unavailable.label(), "unavailable");
    assert_eq!(KmsOutcome::Refused.label(), "refused");
}

fn node_under_alias(kms: &FakeKms, access_key: &str) -> Node {
    let requests = Requests::default();
    let mut settings = settings(&[]);
    settings.key_id = "alias/ostrel".to_owned();
    let provider = AwsKmsKeyProvider::new(&client(kms, access_key), settings, requests.sink());
    Node { provider, requests }
}

#[tokio::test]
async fn a_dek_made_under_an_alias_is_unwrapped_with_the_key_the_alias_named_even_after_the_alias_moved() {
    let kms = kms_with_keys().await;
    kms.create_alias("alias/ostrel", "key-default");
    let maker = node_under_alias(&kms, NODE_A);
    let reader = node_under_alias(&kms, NODE_B);
    let (plain, wrapped) = maker
        .provider
        .new_dek(&DekScope::cluster())
        .await
        .expect("the key is enabled");
    kms.repoint_alias("alias/ostrel", "key-acme");

    let opened = reader
        .provider
        .unwrap(&wrapped)
        .await
        .expect("the DEK is still opened by the key that made it");

    assert_eq!(wrapped.master_key_id, ARN_DEFAULT);
    assert_eq!(opened.as_bytes(), plain.as_bytes());
    assert_eq!(
        reader.requests.seen(),
        vec![request(Called::Decrypt, KmsOutcome::Ok)]
    );
}

#[tokio::test]
async fn an_answer_of_5xx_is_unavailable_and_so_is_one_with_a_credential_code() {
    let kms = kms_with_keys().await;
    let node = node(&kms, NODE_A, &[]);
    kms.fail_next(500, "InternalFailure", 1);
    let server = node.provider.new_dek(&DekScope::cluster()).await;
    kms.fail_next(400, "ExpiredTokenException", 1);
    let expired = node.provider.new_dek(&DekScope::cluster()).await;

    assert_eq!(
        server.map(|_| ()).expect_err("5xx"),
        ProviderError::Unavailable {
            reason: "InternalFailure: the fake fails on demand".to_owned()
        }
    );
    assert_eq!(
        expired.map(|_| ()).expect_err("expired"),
        ProviderError::Unavailable {
            reason: "ExpiredTokenException: the fake fails on demand".to_owned()
        }
    );
    assert_eq!(
        node.requests.seen(),
        vec![
            request(Called::GenerateDataKey, KmsOutcome::Unavailable),
            request(Called::GenerateDataKey, KmsOutcome::Unavailable)
        ]
    );
}

#[tokio::test]
async fn a_request_that_is_not_answered_is_unavailable_when_the_attempt_timeout_has_passed() {
    let kms = kms_with_keys().await;
    let node = node(&kms, NODE_A, &[]);
    let provider = node.provider.with_attempt_timeout(std::time::Duration::from_millis(200));
    kms.stall_next(1);

    let failure = provider
        .new_dek(&DekScope::cluster())
        .await
        .map(|_| ())
        .expect_err("no answer");

    assert!(
        matches!(failure, ProviderError::Unavailable { .. }),
        "{failure}"
    );
    assert_eq!(
        node.requests.seen(),
        vec![request(Called::GenerateDataKey, KmsOutcome::Unavailable)]
    );
    assert_eq!(kms.requests(NODE_A, KmsOperation::GenerateDataKey), 1);
}

#[tokio::test]
async fn a_request_the_sdk_cannot_build_is_a_refusal_that_asking_again_would_not_change() {
    let requests = Requests::default();
    let client = aws_sdk_kms::Client::from_conf(
        aws_sdk_kms::Config::builder()
            .behavior_version(BehaviorVersion::latest())
            .credentials_provider(Credentials::new(NODE_A, "secret", None, None, "test"))
            .build(),
    );
    let provider = AwsKmsKeyProvider::new(&client, settings(&[]), requests.sink());

    let failure = provider
        .new_dek(&DekScope::cluster())
        .await
        .map(|_| ())
        .expect_err("no region and no endpoint");

    assert!(matches!(failure, ProviderError::Refused { .. }), "{failure}");
    assert_eq!(
        requests.seen(),
        vec![request(Called::GenerateDataKey, KmsOutcome::Refused)]
    );
}
