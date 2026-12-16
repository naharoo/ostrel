use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use aws_sdk_kms::config::{BehaviorVersion, Credentials, Region};
use ostrel_backend::types::{DekId, Ts, WrappedDek};
use ostrel_backend::{BackendError, Clock, ManualClock};
use ostrel_config::{
    CapsConfig, ConfigDuration, DekCacheConfig, DekRotationConfig, DekScope as Granularity,
    PayloadEncryptionConfig,
};
use ostrel_crypto::{
    AwsKmsKeyProvider, AwsKmsSettings, DekCreated, DekCreatedSink, DekError, DekManager, DekPolicy,
    DekScope, DekStore, KeyProvider, ProviderError,
};

use crate::fake_kms::{FakeKms, KmsOperation};

const NODE_A: &str = "AKIAFAKENODEA";
const NODE_B: &str = "AKIAFAKENODEB";
const MAX_AGE: Duration = Duration::from_hours(1);
const CACHE_TTL: Duration = Duration::from_mins(5);
const MILLI: Duration = Duration::from_millis(1);
const START: i64 = 1_000_000_000_000_000;

#[derive(Default)]
struct Deks(Mutex<HashMap<String, WrappedDek>>);

#[async_trait]
impl DekStore for Deks {
    async fn put_dek(&self, dek: WrappedDek) -> Result<(), BackendError> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(dek.dek_id.clone(), dek);
        Ok(())
    }

    async fn dek(&self, id: &DekId) -> Result<Option<WrappedDek>, BackendError> {
        Ok(self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&id.to_string())
            .cloned())
    }
}

struct Cluster {
    kms: FakeKms,
    store: Arc<Deks>,
    clock: Arc<ManualClock>,
}

impl Cluster {
    async fn new() -> Self {
        let kms = FakeKms::start().await;
        kms.create_key("key-default");
        kms.create_key("key-acme");
        Self {
            kms,
            store: Arc::new(Deks::default()),
            clock: Arc::new(ManualClock::new(
                Ts::try_from(START).expect("after the epoch"),
            )),
        }
    }

    fn advance(&self, by: Duration) {
        self.clock.advance(by).expect("the clock moves");
    }

    /// A node that reaches the fake as `access_key`, and whose tenant `acme` has a KMS key of its own.
    fn node(&self, access_key: &str) -> DekManager {
        self.node_timing_out_after(access_key, None)
    }

    /// A node whose requests to KMS are given up on after `attempt`, where it is `Some`.
    fn node_timing_out_after(&self, access_key: &str, attempt: Option<Duration>) -> DekManager {
        let client = aws_sdk_kms::Client::from_conf(
            aws_sdk_kms::Config::builder()
                .behavior_version(BehaviorVersion::latest())
                .region(Region::new("eu-west-1"))
                .endpoint_url(self.kms.endpoint())
                .credentials_provider(Credentials::new(access_key, "secret", None, None, "test"))
                .build(),
        );
        let settings = AwsKmsSettings {
            cluster: "c".to_owned(),
            key_id: "key-default".to_owned(),
            tenant_keys: BTreeMap::from([("acme".to_owned(), "key-acme".to_owned())]),
        };
        let keyed = settings.clone();
        let mut provider = AwsKmsKeyProvider::new(&client, settings, Arc::new(|_request| {}));
        if let Some(attempt) = attempt {
            provider = provider.with_attempt_timeout(attempt);
        }
        let provider: Arc<dyn KeyProvider> = Arc::new(provider);
        let config = PayloadEncryptionConfig {
            dek_rotation: DekRotationConfig {
                max_age: ConfigDuration::from_secs(MAX_AGE.as_secs()),
                max_uses: 1 << 24,
            },
            dek_cache: DekCacheConfig {
                max_entries: 1_000,
                ttl: ConfigDuration::from_secs(CACHE_TTL.as_secs()),
            },
            ..PayloadEncryptionConfig::default()
        };
        let sink: DekCreatedSink = Arc::new(|_made: DekCreated| {});
        DekManager::new(
            provider,
            Arc::clone(&self.store) as Arc<dyn DekStore>,
            Arc::clone(&self.clock) as Arc<dyn Clock>,
            DekPolicy::from_config(&config, &CapsConfig::default()).expect("a valid policy"),
            sink,
        )
        .expect("a known provider")
        .with_revalidation(Arc::new(move |scope: &DekScope| {
            keyed.is_tenant_keyed(scope)
        }))
    }
}

fn scope(tenant: &str, op: &str) -> DekScope {
    DekScope::of(Granularity::TenantOp, tenant, op)
}

const SCOPES: [(&str, &str); 4] = [
    ("acme", "charge"),
    ("acme", "refund"),
    ("globex", "charge"),
    ("globex", "refund"),
];

#[tokio::test]
async fn a_node_asks_kms_for_one_data_key_per_tenant_and_op_per_rotation_however_many_calls_it_seals()
 {
    let cluster = Cluster::new().await;
    let node = cluster.node(NODE_A);

    for _ in 0..50 {
        for (tenant, op) in SCOPES {
            node.sealing_key(&scope(tenant, op)).await.expect("a DEK");
        }
    }
    cluster.advance(MAX_AGE.saturating_sub(MILLI));
    for (tenant, op) in SCOPES {
        node.sealing_key(&scope(tenant, op)).await.expect("a DEK");
    }
    assert_eq!(
        cluster.kms.requests(NODE_A, KmsOperation::GenerateDataKey),
        4
    );

    cluster.advance(MILLI);
    for _ in 0..50 {
        for (tenant, op) in SCOPES {
            node.sealing_key(&scope(tenant, op)).await.expect("a DEK");
        }
    }

    assert_eq!(
        cluster.kms.requests(NODE_A, KmsOperation::GenerateDataKey),
        8
    );
}

#[tokio::test]
async fn a_node_asks_kms_once_for_each_dek_another_node_made_that_it_opens() {
    let cluster = Cluster::new().await;
    let maker = cluster.node(NODE_A);
    let reader = cluster.node(NODE_B);
    let mut sealed = Vec::new();
    for (tenant, op) in SCOPES {
        sealed.push(
            maker
                .sealing_key(&scope(tenant, op))
                .await
                .expect("a DEK")
                .dek_id,
        );
    }

    for _ in 0..3 {
        for dek_id in &sealed {
            reader
                .opening_key(dek_id)
                .await
                .expect("the keys are enabled");
        }
    }

    assert_eq!(cluster.kms.requests(NODE_B, KmsOperation::Decrypt), 4);
    assert_eq!(
        cluster.kms.requests(NODE_B, KmsOperation::GenerateDataKey),
        0
    );
    assert_eq!(cluster.kms.requests(NODE_A, KmsOperation::Decrypt), 0);
}

#[tokio::test]
async fn a_tenant_whose_key_is_disabled_is_cut_off_within_the_cache_ttl_on_both_sides_and_others_are_not()
 {
    let cluster = Cluster::new().await;
    let maker = cluster.node(NODE_A);
    let reader = cluster.node(NODE_B);
    let acme = maker
        .sealing_key(&scope("acme", "charge"))
        .await
        .expect("a DEK");
    let globex = maker
        .sealing_key(&scope("globex", "charge"))
        .await
        .expect("a DEK");
    reader.opening_key(&acme.dek_id).await.expect("enabled");
    reader.opening_key(&globex.dek_id).await.expect("enabled");
    cluster.kms.disable_key("key-acme");

    cluster.advance(CACHE_TTL.saturating_sub(MILLI));
    let sealing_before = maker
        .sealing_key(&scope("acme", "charge"))
        .await
        .map(|_| ());
    let opening_before = reader.opening_key(&acme.dek_id).await.map(|_| ());
    cluster.advance(MILLI);
    let sealing_at = maker
        .sealing_key(&scope("acme", "charge"))
        .await
        .map(|_| ());
    let opening_at = reader.opening_key(&acme.dek_id).await.map(|_| ());

    assert!(sealing_before.is_ok());
    assert!(opening_before.is_ok());
    let refusal = ProviderError::Refused {
        reason: "DisabledException: the key is disabled".to_owned(),
    };
    for failure in [sealing_at, opening_at] {
        assert!(
            matches!(&failure, Err(DekError::Provider(refused)) if *refused == refusal),
            "{failure:?}"
        );
    }
    maker
        .sealing_key(&scope("globex", "charge"))
        .await
        .expect("not shredded");
    reader
        .opening_key(&globex.dek_id)
        .await
        .expect("not shredded");
}

#[tokio::test]
async fn the_decrypts_of_a_keyed_scope_are_one_per_cache_ttl_however_many_calls_are_sealed() {
    let cluster = Cluster::new().await;
    let node = cluster.node(NODE_A);

    for period in 0..3u32 {
        for _ in 0..20 {
            node.sealing_key(&scope("acme", "charge"))
                .await
                .expect("a DEK");
        }
        assert_eq!(
            cluster.kms.requests(NODE_A, KmsOperation::Decrypt),
            u64::from(period),
            "period {period}"
        );
        cluster.advance(CACHE_TTL);
    }
}

const ATTEMPT: Duration = Duration::from_secs(2);

#[tokio::test]
async fn a_key_of_one_tenant_that_kms_does_not_answer_for_holds_back_no_other_tenant_sealing() {
    let cluster = Cluster::new().await;
    let node = Arc::new(cluster.node_timing_out_after(NODE_A, Some(ATTEMPT)));
    cluster.kms.stall_next(1);
    let stalled = {
        let node = Arc::clone(&node);
        tokio::spawn(async move { node.sealing_key(&scope("acme", "charge")).await.map(|_| ()) })
    };
    cluster.kms.until_stalled().await;

    node.sealing_key(&scope("globex", "charge"))
        .await
        .expect("another tenant is served while the first waits");

    assert!(
        !stalled.is_finished(),
        "the first tenant is still waiting for its answer"
    );
    let failure = stalled.await.expect("joins").expect_err("no answer");
    assert!(
        matches!(
            &failure,
            DekError::Provider(ProviderError::Unavailable { .. })
        ),
        "{failure:?}"
    );
}

#[tokio::test]
async fn a_dek_that_kms_does_not_answer_the_decrypt_of_holds_back_the_opening_of_no_other_dek() {
    let cluster = Cluster::new().await;
    let maker = cluster.node(NODE_A);
    let reader = Arc::new(cluster.node_timing_out_after(NODE_B, Some(ATTEMPT)));
    let acme = maker
        .sealing_key(&scope("acme", "charge"))
        .await
        .expect("a DEK");
    let globex = maker
        .sealing_key(&scope("globex", "charge"))
        .await
        .expect("a DEK");
    cluster.kms.stall_next(1);
    let stalled = {
        let reader = Arc::clone(&reader);
        let id = acme.dek_id.clone();
        tokio::spawn(async move { reader.opening_key(&id).await.map(|_| ()) })
    };
    cluster.kms.until_stalled().await;

    reader
        .opening_key(&globex.dek_id)
        .await
        .expect("another DEK opens while the first waits");

    assert!(!stalled.is_finished());
    stalled.await.expect("joins").expect_err("no answer");
}
