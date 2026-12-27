//! A cluster, a contract, Clients and clocks shared by the core's unit tests.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::{Arc, mpsc};

use crate::node_clock::NodeClock;
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use ostrel_auth::authz::AuthzDefaultRules;
use ostrel_auth::cel::{Attributes, CelCompiler, CelLimits, ClientIdentity};
use ostrel_auth::client::{
    AccessTokenSettings, AccessTokens, ClientAuth, ClientRegistry, Federation, JwksRefreshPolicy,
    SigningKeySet,
};
use ostrel_auth::tenancy::TenantExpression;
use ostrel_backend::types::{Admission, Made, 
    BranchRecord, BranchTarget, CallRecord, CallState, ClaimId, ClaimRequest, CollectRule,
    DispatchSpec, ExpiryId, ExpiryKind, ExpirySubject, NewCall, Registration, Revision,
    RevisionMeta, RevisionNumber, SessionId, Target,
};
use ostrel_backend::{Backend as _, Clock, ManualClock};
use ostrel_config::{
    ClientAuthConfig, ClientEntry, ClientMethods, ClientSecretHash, ClientSecretMethod,
    ClusterConfig, ConfigDuration, ListenerConfig, SecretRef, SecretSource,
};
use ostrel_gateway_proto::canonical_descriptor_set::canonicalize;
use ostrel_gateway_proto::identifiers::{
    AttemptNumber, AttemptRef, Branch, CallId, GroupName, OpId, RegId,
};
use ostrel_gateway_proto::ostrel::FILE_DESCRIPTOR_SET;
use ostrel_gateway_proto::ostrel::gateway::v1::{ExchangePattern, TraceContext};
use ostrel_gateway_proto::ostrel::group_selection;
use ostrel_gateway_proto::ostrel::{Delivery, Dispatch, Jitter, RetryOn};
use ostrel_proto::ostrel::internal::v1::{CallRecordInit, PolicySnapshot, policy_snapshot};
use ostrel_registry::ContractRules;
use ostrel_registry::latest_revisions::LatestRevisions;
use ostrel_registry::op_policy::ClusterPolicy;
use ostrel_values::{NodeId, Ts};
use protox::Compiler;
use protox::file::{
    ChainFileResolver, DescriptorSetFileResolver, File, FileResolver, GoogleFileResolver,
};
use serde_json::json;

use crate::admission::caller::Caller;
use crate::dispatch::{GroupDraw, Reselection};
use crate::test_backend::FakeBackend;

/// The local clock of the node under test: 2027-01-15T08:00:00Z.
/// The node the dispatchers of the core's tests ask the Backend as: one for the whole process, and never a node
/// a test registers a Responder on.
pub(crate) fn asking_node() -> NodeId {
    static NODE: std::sync::LazyLock<NodeId> = std::sync::LazyLock::new(NodeId::generate);
    *NODE
}

pub(crate) const LOCAL_START_MICROS: i64 = 1_800_000_000_000_000;
/// The Backend's clock runs this far ahead of the node's.
pub(crate) const BACKEND_AHEAD: Duration = Duration::from_secs(5);

const ISSUER: &str = "https://ostrel.internal.acme.com";
const P256_D: &str = "vl_hWlSc_IQjocmMpRu2DpJPG07SjqFxpVwyKxMoWnc";
const P256_X: &str = "ZB0md2npgeeb7K35D6Oy_KQGIJm8n0O-dSN17ECY1g4";
const P256_Y: &str = "mDLYHogWVoDB_F8kP7DS6-JQULUDP_NCVWruFsZKxdw";

/// Listener `internal` (grpc) serves `internal`, `public` (http) serves `public`, `anonymous` (grpc) serves
/// `internal` without client auth. Calling and serving are allowed to `orders-app` by default; the tenant
/// comes from the Client's `tenant` label. Timeouts are capped at one minute.
pub(crate) const CLUSTER_YAML: &str = r#"
cluster:
  name: test
backend:
  kind: memory
listeners:
  - name: internal
    kind: grpc
    bind: 0.0.0.0:7700
    expose: [internal]
  - name: public
    kind: http
    bind: 0.0.0.0:7701
    expose: [public]
  - name: anonymous
    kind: grpc
    bind: 0.0.0.0:7702
    expose: [internal]
    require_client_auth: false
  - name: internal-http
    kind: http
    bind: 0.0.0.0:7703
    expose: [internal]
caps:
  max_timeout: 1m
auth:
  authz:
    default_call: "client.id == 'orders-app'"
    default_serve: "client.id == 'orders-app'"
metadata:
  allowed_prefixes: ["x-acme-"]
  max_entries: 3
  max_total_bytes: 64
housekeeping:
  stop_grace: 5s
"#;

/// The `acme.orders.v1` contract the admission tests call. `Slow` and `SlowPublic` exceed the timeout cap and
/// `Garbled`'s options do not read, so all three are INVALID.
pub(crate) const ORDERS_CONTRACT: &str = r#"
message CreateOrder { string sku = 1; uint32 quantity = 2; }
message Order { string id = 1; }
service Orders {
  rpc Create(CreateOrder) returns (Order);
  rpc Watch(CreateOrder) returns (stream Order);
  rpc Upload(stream CreateOrder) returns (Order) { option (ostrel.op) = { expose: ["internal", "public"] }; }
  rpc Lookup(CreateOrder) returns (Order) { option (ostrel.op) = { expose: ["public"] }; }
  rpc Shared(CreateOrder) returns (Order) { option (ostrel.op) = { expose: ["internal", "public"] }; }
  rpc Legacy(CreateOrder) returns (Order) { option deprecated = true; }
  rpc Encrypted(CreateOrder) returns (Order) { option (ostrel.op) = { encrypt_payloads: true }; }
  rpc Slow(CreateOrder) returns (Order) { option (ostrel.op) = { timeout: "2m" }; }
  rpc SlowPublic(CreateOrder) returns (Order) { option (ostrel.op) = { timeout: "2m", expose: ["public"] }; }
  rpc Garbled(CreateOrder) returns (Order) { option (ostrel.op) = { timeout: "soon" }; }
  rpc Small(CreateOrder) returns (Order) { option (ostrel.op) = { max_request_bytes: 4 }; }
  rpc Bulk(CreateOrder) returns (Order) { option (ostrel.op) = { authz: { call: "request.quantity < 10" } }; }
  rpc Pinned(CreateOrder) returns (Order) {
    option (ostrel.op) = { group_selection: { mode: TARGETED, target: "'tenant-' + tenant" } };
  }
  rpc Routed(CreateOrder) returns (Order) { option (ostrel.op) = { group_selection: { mode: TARGETED } }; }
  rpc Unpinned(CreateOrder) returns (Order) {
    option (ostrel.op) = { group_selection: { mode: TARGETED, target: "'not a group'" } };
  }
  rpc Ordered(CreateOrder) returns (Order) {
    option (ostrel.op) = { group_selection: { mode: PREFERRED, preferred: ["eu", "us"] } };
  }
  rpc Patient(CreateOrder) returns (Order) { option (ostrel.op) = { wait_for_responder: "5s" }; }
  rpc PatientDurable(CreateOrder) returns (Order) {
    option (ostrel.op) = { delivery: AT_LEAST_ONCE, idempotency: { key_field: "sku" }, wait_for_responder: "5s" };
  }
  rpc PatientPinnedDurable(CreateOrder) returns (Order) {
    option (ostrel.op) = {
      delivery: AT_LEAST_ONCE, idempotency: { key_field: "sku" }, wait_for_responder: "5s",
      group_selection: { mode: TARGETED, target: "'tenant-' + tenant" }
    };
  }
  rpc PatientOrderedDurable(CreateOrder) returns (Order) {
    option (ostrel.op) = {
      delivery: AT_LEAST_ONCE, idempotency: { key_field: "sku" }, wait_for_responder: "5s",
      group_selection: { mode: PREFERRED, preferred: ["eu", "us"] }
    };
  }
  rpc PatientRetrying(CreateOrder) returns (Order) {
    option (ostrel.op) = {
      wait_for_responder: "5s",
      retry: {
        max_attempts: 3, retry_on: [NO_RESPONDERS],
        backoff: { initial: "1s", multiplier: 2.0, max: "30s", jitter: NONE }
      }
    };
  }
  rpc PatientSingleAttempt(CreateOrder) returns (Order) {
    option (ostrel.op) = {
      wait_for_responder: "5s",
      retry: {
        max_attempts: 1, retry_on: [NO_RESPONDERS],
        backoff: { initial: "1s", multiplier: 2.0, max: "30s", jitter: NONE }
      }
    };
  }
  rpc Reporting(CreateOrder) returns (Order) { option (ostrel.op) = { progress_interval: "5s" }; }
  rpc Persistent(CreateOrder) returns (Order) {
    option (ostrel.op) = {
      retry: {
        max_attempts: 10, retry_on: [THROTTLED, UNAVAILABLE],
        backoff: { initial: "1s", multiplier: 2.0, max: "1s", jitter: NONE }
      }
    };
  }
  rpc Bounded(CreateOrder) returns (Order) {
    option (ostrel.op) = {
      retry: {
        max_attempts: 3, retry_on: [THROTTLED, UNAVAILABLE],
        backoff: { initial: "1s", multiplier: 2.0, max: "30s", jitter: NONE }
      }
    };
  }
  rpc BoundedThrottled(CreateOrder) returns (Order) {
    option (ostrel.op) = {
      retry: {
        max_attempts: 3, retry_on: [THROTTLED],
        backoff: { initial: "1s", multiplier: 2.0, max: "30s", jitter: NONE }
      }
    };
  }
  rpc Metered(CreateOrder) returns (Order) {
    option (ostrel.op) = {
      quotas: [
        { name: "per-sku", kind: RATE, key: "request.sku", rate_per_second: 2.0, burst: 2 },
        { name: "per-client", kind: CONCURRENCY, key: "client.id", max_in_flight: 3 }
      ]
    };
  }
  rpc MeteredAlike(CreateOrder) returns (Order) {
    option (ostrel.op) = {
      quotas: [{ name: "per-sku", kind: RATE, key: "request.sku", rate_per_second: 50.0, burst: 5 }]
    };
  }
  rpc MeteredLocally(CreateOrder) returns (Order) {
    option (ostrel.op) = {
      quotas: [{ name: "per-sku", kind: RATE, key: "request.sku", rate_per_second: 10.0, burst: 1, mode: LOCAL }]
    };
  }
}
"#;

/// The `acme.orders.v1` ops that claim an idempotency key, one for every way a call can name it. `Shared`
/// scopes its keys to the whole cluster, `Anonymous` computes no scope at all and `Tight` keeps its record for
/// a window of a minute and its cached result to 8 bytes.
pub(crate) const KEYED_CONTRACT: &str = r#"
message Reservation { string reservation_id = 1; string sku = 2; }
message Stamped { string sku = 1; }
message Sequenced { uint64 sequence = 1; }
message Ticketed { optional uint32 ticket = 1; string sku = 2; }
message Filed { bytes digest = 1; }
message Deep { message Inner { string ref = 1; } Inner inner = 1; }
message DeepNumbered { message Inner { uint32 count = 1; } Inner inner = 1; }
message Tagged { string tag = 1; map<string, string> labels = 2; repeated uint32 numbers = 3; }
message Numbered { int32 small = 1; sint64 wide = 2; uint32 tiny = 3; sfixed32 fixed = 4; }
message Scalars {
  enum Level { ZERO = 0; ONE = 1; }
  message Part { string name = 1; }
  double d = 1; float f = 2; int32 i32 = 3; int64 i64 = 4; uint32 u32 = 5; uint64 u64 = 6;
  sint32 s32 = 7; sint64 s64 = 8; fixed32 x32 = 9; fixed64 x64 = 10; sfixed32 sx32 = 11;
  sfixed64 sx64 = 12; bool flag = 13; bytes raw = 14; Level level = 15;
  repeated sint32 signed = 16; repeated string names = 17; repeated Part parts = 18; Part part = 19;
  repeated double doubles = 20;
}
message Atlas { map<string, Scalars.Part> regions = 1; }
message Order { string id = 1; }
service Keyed {
  rpc Reserve(Reservation) returns (Order) { option (ostrel.op) = { idempotency: { key_field: "reservation_id" } }; }
  rpc Stamp(Stamped) returns (Order) { option (ostrel.op) = { idempotency: { key_header: true } }; }
  rpc Sequence(Sequenced) returns (Order) { option (ostrel.op) = { idempotency: { key_field: "sequence" } }; }
  rpc Ticket(Ticketed) returns (Order) { option (ostrel.op) = { idempotency: { key_field: "ticket" } }; }
  rpc File(Filed) returns (Order) { option (ostrel.op) = { idempotency: { key_field: "digest" } }; }
  rpc Nested(Deep) returns (Order) { option (ostrel.op) = { idempotency: { key_field: "inner.ref" } }; }
  rpc Shared(Stamped) returns (Order) {
    option (ostrel.op) = { idempotency: { key_header: true, scope: "'shared'" } };
  }
  rpc SharedOpen(Stamped) returns (Order) {
    option (ostrel.op) = {
      idempotency: { key_header: true, scope: "'shared'" }, authz: { call: "true" }
    };
  }
  rpc Anonymous(Stamped) returns (Order) {
    option (ostrel.op) = { idempotency: { key_header: true, scope: "''" } };
  }
  rpc Tight(Stamped) returns (Order) {
    option (ostrel.op) = { idempotency: { key_header: true, window: "1m", max_cached_result_bytes: 8 } };
  }
  rpc Unscoped(Stamped) returns (Order) {
    option (ostrel.op) = { idempotency: { key_header: true, scope: "user.subject" } };
  }
  rpc Numbered(Numbered) returns (Order) { option (ostrel.op) = { idempotency: { key_field: "small" } }; }
  rpc Wide(Numbered) returns (Order) { option (ostrel.op) = { idempotency: { key_field: "wide" } }; }
  rpc Tiny(Numbered) returns (Order) { option (ostrel.op) = { idempotency: { key_field: "tiny" } }; }
  rpc Fixed(Numbered) returns (Order) { option (ostrel.op) = { idempotency: { key_field: "fixed" } }; }
  rpc Plain(Stamped) returns (Order);
  rpc Forwarding(Stamped) returns (Order) { option (ostrel.op) = { forward_token: true }; }
  rpc Sealed(Stamped) returns (Order) { option (ostrel.op) = { encrypt_payloads: true }; }
  rpc SealedForwarding(Stamped) returns (Order) {
    option (ostrel.op) = { encrypt_payloads: true, forward_token: true };
  }
  rpc Announce(Stamped) returns (Order) {
    option (ostrel.op) = { dispatch: BROADCAST, idempotency: { key_header: true } };
  }
  rpc Durable(Stamped) returns (Order) {
    option (ostrel.op) = { delivery: AT_LEAST_ONCE, idempotency: { key_header: true } };
  }
}
"#;

/// The `acme.orders.v1` contract a responder registers for. Every op's options read, which the responder
/// compatibility check needs of both contracts it compares. `Slow` exceeds the timeout cap and is therefore
/// INVALID, `Watch` is a server-stream, `Patient` waits for a responder and `Reporting` asks its handlers
/// for progress, so the core loop serves none of the three,
/// only `billing-app` may serve `Guarded`, and `Unservable`'s serve rule names a function no node has, so it
/// no longer compiles.
pub(crate) const SERVED_CONTRACT: &str = r#"
message CreateOrder { string sku = 1; uint32 quantity = 2; }
message Order { string id = 1; }
message OutOfStock { string sku = 1; }
service Orders {
  rpc Create(CreateOrder) returns (Order) { option (ostrel.op) = { errors: ["acme.orders.v1.OutOfStock"] }; }
  rpc Lookup(CreateOrder) returns (Order);
  rpc Watch(CreateOrder) returns (stream Order);
  rpc Encrypted(CreateOrder) returns (Order) { option (ostrel.op) = { encrypt_payloads: true }; }
  rpc Slow(CreateOrder) returns (Order) { option (ostrel.op) = { timeout: "2m" }; }
  rpc Patient(CreateOrder) returns (Order) { option (ostrel.op) = { wait_for_responder: "5s" }; }
  rpc Reporting(CreateOrder) returns (Order) { option (ostrel.op) = { progress_interval: "5s" }; }
  rpc Guarded(CreateOrder) returns (Order) {
    option (ostrel.op) = { authz: { serve: "client.id == 'billing-app'" } };
  }
  rpc Unservable(CreateOrder) returns (Order) {
    option (ostrel.op) = { authz: { serve: "serves(group)" } };
  }
}
"#;

const ORDERS_FILE: &str = "acme/orders/v1/orders.proto";
const ORDERS_HEADER: &str = r#"
syntax = "proto3";
package acme.orders.v1;
import "ostrel/options.proto";
"#;

/// A report as a heartbeat carries it, with an id that tells it from another report by its content.
pub(crate) fn reported(
    progress: ostrel_gateway_proto::ostrel::gateway::v1::Progress,
) -> ostrel_backend::types::ReportedProgress {
    let number =
        u64::from(progress.percent.unwrap_or(0)) * 1_000 + progress.message.len() as u64 + 1;
    ostrel_backend::types::ReportedProgress {
        id: ostrel_backend::types::ReportId::from_nonzero(
            std::num::NonZeroU64::new(number).expect("the number is above zero"),
        ),
        progress,
    }
}

pub(crate) fn config() -> ClusterConfig {
    ClusterConfig::from_yaml(CLUSTER_YAML).expect("test config parses")
}

pub(crate) fn listener(name: &str) -> ListenerConfig {
    config()
        .listeners
        .into_iter()
        .find(|listener| listener.name == name)
        .expect("the test cluster has the listener")
}

pub(crate) fn cel_compiler() -> CelCompiler {
    CelCompiler::new(
        CelLimits::new(4096, 100_000, Duration::from_hours(1)).expect("test limits are valid"),
    )
}

pub(crate) fn rules() -> Arc<ContractRules> {
    let config = config();
    Arc::new(ContractRules::new(
        ClusterPolicy::from_config(&config).expect("test cluster policy is valid"),
        cel_compiler(),
        config.listeners,
        config.quotas,
    ))
}

/// The rules of a cluster that has a payload encryption provider.
pub(crate) fn rules_with_provider() -> Arc<ContractRules> {
    let config = config();
    Arc::new(
        ContractRules::new(
            ClusterPolicy::from_config(&config).expect("test cluster policy is valid"),
            cel_compiler(),
            config.listeners,
            config.quotas,
        )
        .with_payload_encryption(true),
    )
}

pub(crate) fn op(text: &str) -> OpId {
    text.parse().expect("test OpId is valid")
}

/// A trimmed copy of protovalidate's `buf/validate/validate.proto`, with only the string length rules, that
/// keeps its names and numbers so that a test contract can state a rule.
const VALIDATE_FILE: &str = "buf/validate/validate.proto";
const VALIDATE_PROTO: &str = r#"
syntax = "proto2";
package buf.validate;
import "google/protobuf/descriptor.proto";
extend google.protobuf.FieldOptions { optional FieldRules field = 1159; }
message FieldRules {
  oneof type { StringRules string = 14; }
}
message StringRules {
  optional uint64 min_len = 2;
}
"#;

struct InlineFiles(Vec<(String, String)>);

impl FileResolver for InlineFiles {
    fn open_file(&self, name: &str) -> Result<File, protox::Error> {
        self.0
            .iter()
            .find(|(file_name, _)| file_name == name)
            .map_or_else(
                || Err(protox::Error::file_not_found(name)),
                |(_, source)| File::from_source(name, source),
            )
    }
}

/// The canonical descriptor set of the `acme.orders.v1` contract whose source after the header is `body`.
fn orders_descriptor_set(
    body: &str,
) -> ostrel_gateway_proto::canonical_descriptor_set::CanonicalDescriptorSet {
    let mut resolver = ChainFileResolver::new();
    resolver.add(InlineFiles(vec![
        (ORDERS_FILE.to_owned(), format!("{ORDERS_HEADER}{body}")),
        (VALIDATE_FILE.to_owned(), VALIDATE_PROTO.to_owned()),
    ]));
    resolver.add(
        DescriptorSetFileResolver::decode(FILE_DESCRIPTOR_SET)
            .expect("Ostrel's descriptor set decodes"),
    );
    resolver.add(GoogleFileResolver::new());
    let mut compiler = Compiler::with_file_resolver(resolver);
    compiler
        .open_files([ORDERS_FILE])
        .expect("test sources compile");
    canonicalize(&compiler.descriptor_pool().encode_to_vec())
        .expect("test descriptor set canonicalizes")
}

/// Revision `number` of the `acme.orders.v1` contract `body`, as the Backend returns it.
pub(crate) fn orders_revision(body: &str, number: u32) -> Revision {
    let canonical = orders_descriptor_set(body);
    Revision {
        meta: RevisionMeta {
            package: "acme.orders.v1".parse().expect("test package is valid"),
            revision: RevisionNumber::try_from(number).expect("test revision number is valid"),
            content_hash: canonical.content_hash().clone(),
            pushed_by: "orders-team".to_owned(),
            pushed_at: Ts::UNIX_EPOCH,
            forced: false,
            change_summary: String::new(),
        },
        descriptor_set: Bytes::from(canonical.into_bytes()),
    }
}

/// An empty message of the `acme.orders.v1` type `name`, of the keyed contract.
pub(crate) fn keyed_message(name: &str) -> prost_reflect::DynamicMessage {
    let revision = orders_revision(KEYED_CONTRACT, 1);
    let pool = prost_reflect::DescriptorPool::decode(revision.descriptor_set.as_ref())
        .expect("test descriptor set decodes");
    let message = pool
        .get_message_by_name(&format!("acme.orders.v1.{name}"))
        .expect("the keyed contract declares the message");
    prost_reflect::DynamicMessage::new(message)
}

/// The request payload of a `CreateOrder` with `quantity` items of the SKU `A-1`, encoded.
pub(crate) fn create_order_payload(quantity: u32) -> Vec<u8> {
    let revision = orders_revision(ORDERS_CONTRACT, 1);
    let pool = prost_reflect::DescriptorPool::decode(revision.descriptor_set.as_ref())
        .expect("test descriptor set decodes");
    let message = pool
        .get_message_by_name("acme.orders.v1.CreateOrder")
        .expect("CreateOrder is declared");
    let mut request = prost_reflect::DynamicMessage::new(message);
    request.set_field_by_name("sku", prost_reflect::Value::String("A-1".to_owned()));
    request.set_field_by_name("quantity", prost_reflect::Value::U32(quantity));
    prost::Message::encode_to_vec(&request)
}

/// The node's latest revisions after it synced from `backend`.
pub(crate) async fn synced_revisions(backend: &FakeBackend) -> Arc<LatestRevisions> {
    synced_revisions_under(backend, rules()).await
}

/// The node's latest revisions after it synced from `backend`, under `rules`.
pub(crate) async fn synced_revisions_under(
    backend: &FakeBackend,
    rules: Arc<ContractRules>,
) -> Arc<LatestRevisions> {
    let latest = LatestRevisions::new(rules);
    let synced = latest
        .sync(backend)
        .await
        .expect("the fake Backend lists contracts");
    assert_eq!(synced.failed, Vec::new(), "every test revision loads");
    Arc::new(latest)
}

/// `{ "keys": [...] }` with the one active P-256 signing key.
fn signing_keys() -> SigningKeySet {
    SigningKeySet::from_json(
        json!({"keys": [
            {"kid": "sk-1", "status": "active",
             "jwk": {"kty": "EC", "crv": "P-256", "x": P256_X, "y": P256_Y, "d": P256_D}},
        ]})
        .to_string()
        .as_bytes(),
    )
    .expect("test signing keys are valid")
}

fn client(id: &str, enabled: bool, labels: &[(&str, &str)]) -> ClientEntry {
    ClientEntry {
        id: id.to_owned(),
        enabled,
        labels: labels
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect::<BTreeMap<_, _>>(),
        methods: ClientMethods::default(),
    }
}

/// A Client whose secret hash comes from the environment.
fn client_with_a_secret(id: &str) -> ClientEntry {
    ClientEntry {
        id: id.to_owned(),
        enabled: true,
        labels: BTreeMap::new(),
        methods: ClientMethods {
            client_secret: Some(ClientSecretMethod {
                hash: ClientSecretHash::Reference(SecretRef::Env(
                    "OSTREL_TEST_CLIENT_HASH".to_owned(),
                )),
            }),
            ..ClientMethods::default()
        },
    }
}

/// A Client whose secret hash comes from a file.
fn client_with_a_secret_file(id: &str) -> ClientEntry {
    ClientEntry {
        id: id.to_owned(),
        enabled: true,
        labels: BTreeMap::new(),
        methods: ClientMethods {
            client_secret: Some(ClientSecretMethod {
                hash: ClientSecretHash::Reference(SecretRef::File(PathBuf::from(
                    "clients/secret.hash",
                ))),
            }),
            ..ClientMethods::default()
        },
    }
}

/// `orders-app` (label `tenant: acme`), `billing-app` (no labels) and the disabled `retired-app`.
fn client_auth_config() -> ClientAuthConfig {
    ClientAuthConfig {
        issuer: ISSUER.to_owned(),
        token_endpoint: None,
        audience: Some("ostrel-test".to_owned()),
        token_ttl: ConfigDuration::from_mins(15),
        token_rate_per_second: 20,
        token_burst: 40,
        signing_keys: SecretRef::Env("OSTREL_SIGNING_KEYS".to_owned()),
        federation: Vec::new(),
        clients: vec![
            client("orders-app", true, &[("tenant", "acme")]),
            client("billing-app", true, &[]),
            client("retired-app", false, &[]),
            client_with_a_secret("secret-app"),
            client_with_a_secret_file("file-secret-app"),
        ],
        clients_files: vec!["clients/*.yaml".to_owned()],
    }
}

/// The argon2id hash of a client secret, with the smallest parameters, so the tests stay fast.
const CLIENT_SECRET_HASH: &str =
    "$argon2id$v=19$m=8,t=1,p=1$c2FsdHNhbHRzYWx0c2FsdA$PNTacFLFmgjMvvaV17Xp6rKPr7/EbMPkJtZBCt/QVKQ";

/// The secrets of the test cluster: the client hash comes from the environment, no file holds a secret.
fn secrets() -> SecretSource<'static> {
    SecretSource {
        env_var: &|_| Some(std::ffi::OsString::from(CLIENT_SECRET_HASH)),
        read_file: &|_| Ok(CLIENT_SECRET_HASH.as_bytes().to_vec()),
    }
}

/// The client registry of the test cluster: the inline clients and one registry file with no client.
fn client_registry() -> ClientRegistry {
    ClientRegistry::load(
        &client_auth_config(),
        |pattern| Ok(vec![PathBuf::from(pattern)]),
        |_| Ok("[]".to_owned()),
        &secrets(),
    )
    .expect("test client registry loads")
}

fn access_tokens() -> AccessTokens {
    AccessTokens::new(
        AccessTokenSettings::from_config(&client_auth_config(), "test")
            .expect("test token settings are valid"),
        signing_keys(),
    )
}

pub(crate) fn client_auth() -> Arc<ClientAuth> {
    Arc::new(ClientAuth::new(
        client_registry(),
        access_tokens(),
        Federation::new(
            Vec::new(),
            &cel_compiler(),
            JwksRefreshPolicy::new(Duration::from_mins(10), Duration::from_secs(30))
                .expect("test refresh policy is valid"),
        )
        .expect("test federation builds"),
    ))
}

/// Client auth that admits every Client, signing with the test keys.
pub(crate) fn open_client_auth() -> Arc<ClientAuth> {
    Arc::new(ClientAuth::open_to_anyone(access_tokens()))
}

/// An access token for `client_id` issued at `at`, valid for 15 minutes; also for a disabled Client, which
/// was enabled when it was issued.
pub(crate) fn access_token(client_id: &str, at: SystemTime) -> String {
    access_token_of_issuer(ISSUER, client_id, at)
}

/// The access token of `client_id` as an issuer named `issuer` signs it, with the keys of the test cluster.
pub(crate) fn access_token_of_issuer(issuer: &str, client_id: &str, at: SystemTime) -> String {
    let mut config = client_auth_config();
    config.issuer = issuer.to_owned();
    for entry in &mut config.clients {
        entry.enabled = true;
    }
    let registry = ClientRegistry::load(
        &config,
        |pattern| Ok(vec![PathBuf::from(pattern)]),
        |_| Ok("[]".to_owned()),
        &secrets(),
    )
    .expect("test client registry loads");
    let client = registry.get(client_id).expect("the test Client exists");
    AccessTokens::new(
        AccessTokenSettings::from_config(&config, "test").expect("test token settings are valid"),
        signing_keys(),
    )
    .issue(client, at)
    .expect("test token is issued")
    .token
    .expose()
    .to_owned()
}

/// The key set a user issuer of the tests fetches: the public keys the test client tokens are signed with.
pub(crate) fn test_key_set() -> ostrel_auth::jwt::KeySet {
    ostrel_auth::jwt::KeySet::from_jwks_document(access_tokens().jwks().to_string().as_bytes())
        .expect("the test signing keys publish a key set")
}

/// A key-set fetch that serves `answer` every time and counts its calls in `fetches`.
pub(crate) fn fetching(
    answer: Result<ostrel_auth::jwt::KeySet, ostrel_auth::client::JwksFetchError>,
    fetches: Arc<std::sync::atomic::AtomicUsize>,
) -> ostrel_auth::client::FetchKeySet {
    Arc::new(move || {
        fetches.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let answer = answer.clone();
        Box::pin(async move { answer })
    })
}

pub(crate) fn unreachable_keys() -> ostrel_auth::client::JwksFetchError {
    ostrel_auth::client::JwksFetchError::Unreachable {
        url: "https://idp.test/jwks".to_owned(),
    }
}

/// A user issuer that trusts the issuer of the test client tokens, so that such a token is also a user token:
/// the `subject` is the token's `sub` (the client id it was issued for), the `tenant` the `tenant` label the
/// token carries, and a `subject` is required.
pub(crate) fn user_issuer() -> ostrel_config::TokenIssuer {
    ostrel_config::TokenIssuer {
        name: "idp".to_owned(),
        issuer: ISSUER.to_owned(),
        jwks_uri: None,
        audiences: vec!["ostrel-test".to_owned()],
        algorithms: vec![ostrel_config::SigningAlgorithm::Es256],
        clock_skew: ConfigDuration::from_secs(30),
        attributes: [
            (
                "subject".to_owned(),
                ostrel_config::CelExpression::new("claims.sub"),
            ),
            (
                "tenant".to_owned(),
                ostrel_config::CelExpression::new("claims.ostrel_labels.tenant"),
            ),
        ]
        .into(),
        required_attributes: vec!["subject".to_owned()],
    }
}

/// A refusal log that says a refusal at once and then at most once in its interval, on the process's own clock.
pub(crate) fn saying_refusals() -> ostrel_auth::user_auth::RefusalLog {
    let origin = std::time::Instant::now();
    ostrel_auth::user_auth::RefusalLog::new(
        ostrel_auth::user_auth::REFUSAL_LOG_INTERVAL,
        Arc::new(move || origin.elapsed()),
    )
}

/// A second user issuer, which signs with the same keys under `issuer`.
pub(crate) fn user_issuer_named(issuer: &str) -> ostrel_config::TokenIssuer {
    ostrel_config::TokenIssuer {
        name: issuer.to_owned(),
        issuer: issuer.to_owned(),
        ..user_issuer()
    }
}

pub(crate) fn user_auth_of(
    issuers: Vec<(ostrel_config::TokenIssuer, ostrel_auth::client::FetchKeySet)>,
) -> Arc<ostrel_auth::user_auth::UserAuth> {
    Arc::new(ostrel_auth::user_auth::UserAuth::verified(
        Some(
            ostrel_auth::token_issuers::TokenIssuers::new(
                issuers,
                &cel_compiler(),
                JwksRefreshPolicy::new(Duration::from_mins(10), Duration::from_secs(30))
                    .expect("test refresh policy is valid"),
            )
            .expect("test user issuers are valid"),
        ),
        saying_refusals(),
    ))
}

/// A user auth that trusts [`user_issuer`] and fetches its keys.
pub(crate) fn user_auth() -> Arc<ostrel_auth::user_auth::UserAuth> {
    user_auth_of(vec![(
        user_issuer(),
        fetching(Ok(test_key_set()), Arc::default()),
    )])
}

/// A user auth of a node whose config has no `auth.user` section.
pub(crate) fn no_user_auth() -> Arc<ostrel_auth::user_auth::UserAuth> {
    Arc::new(ostrel_auth::user_auth::UserAuth::verified(
        None,
        saying_refusals(),
    ))
}

pub(crate) fn tenant_expression() -> TenantExpression {
    TenantExpression::compile(&cel_compiler(), &config().tenancy).expect("tenancy compiles")
}

pub(crate) fn authz_defaults() -> AuthzDefaultRules {
    AuthzDefaultRules::compile(&cel_compiler(), &config().auth.authz)
        .expect("test authz defaults compile")
}

/// The authz defaults of the test cluster, except that every client may serve.
pub(crate) fn authz_defaults_serving_every_client() -> AuthzDefaultRules {
    let mut authz = config().auth.authz;
    authz.default_serve = ostrel_config::CelExpression::new("true");
    AuthzDefaultRules::compile(&cel_compiler(), &authz).expect("test authz defaults compile")
}

/// How long a stream of the test fixtures may take no item.
pub(crate) const IDLE_TIMEOUT: Duration = Duration::from_secs(10);

fn streaming_policy(policy: &mut PolicySnapshot) {
    policy.stream = Some(policy_snapshot::Stream {
        window_items: 4,
        window_bytes: 64,
        max_item_bytes: 16,
        max_items: None,
        idle_timeout_ms: u64::try_from(IDLE_TIMEOUT.as_millis())
            .expect("the idle timeout of a test is a few seconds"),
        validate_items: true,
    });
}

/// The settings of a test call that the lifecycle after its admission reads from its record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CallSettings {
    pub(crate) timeout: Duration,
    /// How long a stopping attempt of the call may run before it counts as gone; none for the strict bound.
    pub(crate) stop_grace: Option<Duration>,
    pub(crate) result_retention: Duration,
}

impl Default for CallSettings {
    /// A call with the built-in timeout, no stop grace and a result kept for an hour.
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(30),
            stop_grace: None,
            result_retention: Duration::from_secs(3600),
        }
    }
}

/// The op every call of the lifecycle fixtures invokes.
pub(crate) const CREATE: &str = "acme.orders.v1.Orders/Create";

/// The trace the lifecycle fixtures' call belongs to, as its record stores it.
pub(crate) const CALL_TRACE_ID: &str = "4bf92f3577b34da6a3ce929d0e0e4736";

/// The Client the lifecycle fixtures admit their call for.
pub(crate) const CALLING_CLIENT: &str = "orders-app";

/// The dedup scope the default scope expression gives that Client, whose `tenant` label is `acme`.
pub(crate) const CALLING_SCOPE: &str = "tenant:acme";

/// A party as the core identifies it, with the `tenant` label its tenant comes from.
pub(crate) fn caller(client_id: &str, tenant: &str) -> Caller {
    let labels = if tenant.is_empty() {
        BTreeMap::new()
    } else {
        BTreeMap::from([("tenant".to_owned(), tenant.to_owned())])
    };
    Caller {
        client: ClientIdentity {
            id: client_id.to_owned(),
            labels,
        },
        user: Attributes::default(),
        tenant: tenant.to_owned(),
        anonymous: false,
    }
}

/// The Client the lifecycle fixtures admit their call for, which its rules therefore let attach and cancel.
pub(crate) fn calling_client() -> Caller {
    caller(CALLING_CLIENT, "acme")
}

/// A call of `Create` the Backend holds, with the group and Session a responder claims it from.
pub(crate) struct CallFixture {
    pub(crate) backend: FakeBackend,
    /// The revisions the node loaded, which the call's op is resolved against.
    pub(crate) latest: Arc<LatestRevisions>,
    /// The Backend's clock, which a test advances to reach a deadline or a grace.
    pub(crate) clock: Arc<ManualClock>,
    pub(crate) call_id: CallId,
    pub(crate) deadline: Ts,
    pub(crate) attempt: AttemptRef,
    pub(crate) session: SessionId,
    pub(crate) node_id: NodeId,
    reg_id: RegId,
}

impl CallFixture {
    /// Admits another call, of `op_text`, made by the same Client in the same scope, and answers its id.
    pub(crate) async fn admit_call_of(&self, op_text: &str) -> CallId {
        let mut call = new_call(CallSettings::default(), self.clock.now());
        call.op = op(op_text);
        call.record.op_id = op_text.to_owned();
        let call_id = call.call_id;
        self.backend
            .admit(call)
            .await
            .expect("the test call is admitted");
        self.backend.take_calls();
        call_id
    }

    /// A call the Backend admitted and nothing dispatched yet.
    pub(crate) async fn admitted(settings: CallSettings) -> Self {
        let fixture = Self::new(settings).await;
        fixture.backend.take_calls();
        fixture
    }

    /// A call whose invocation waits in the queue of `eu`, unclaimed.
    pub(crate) async fn queued(settings: CallSettings) -> Self {
        let fixture = Self::new(settings).await;
        fixture.enqueue().await;
        fixture.backend.take_calls();
        fixture
    }

    /// A call the Backend admitted, nothing dispatched yet, whose policy snapshot `tweak` changed.
    pub(crate) async fn admitted_with(
        settings: CallSettings,
        tweak: impl FnOnce(&mut PolicySnapshot),
    ) -> Self {
        let fixture = Self::new_with(settings, tweak).await;
        fixture.backend.take_calls();
        fixture
    }

    /// A call whose invocation waits unclaimed, whose policy snapshot `tweak` changed.
    pub(crate) async fn queued_with(
        settings: CallSettings,
        tweak: impl FnOnce(&mut PolicySnapshot),
    ) -> Self {
        let fixture = Self::new_with(settings, tweak).await;
        fixture.enqueue().await;
        fixture.backend.take_calls();
        fixture
    }

    /// A call of a channel op that no responder claimed yet, whose stream idles out after `IDLE_TIMEOUT`.
    pub(crate) async fn admitted_stream(settings: CallSettings) -> Self {
        Self::admitted_stream_of(ExchangePattern::Channel, settings).await
    }

    /// A call of an op of the streaming `pattern` that no responder claimed yet.
    pub(crate) async fn admitted_stream_of(
        pattern: ExchangePattern,
        settings: CallSettings,
    ) -> Self {
        let fixture = Self::built(settings, pattern, streaming_policy).await;
        fixture.backend.take_calls();
        fixture
    }

    /// A call of a channel op whose attempt a responder claimed and still holds.
    pub(crate) async fn running_stream(settings: CallSettings) -> Self {
        let fixture = Self::built(settings, ExchangePattern::Channel, streaming_policy).await;
        fixture.enqueue().await;
        fixture.claim("claim-1").await;
        fixture.backend.take_calls();
        fixture
    }

    /// A call of a channel op whose attempt a responder claimed and still holds, whose policy snapshot `tweak`
    /// changed after it made the op stream.
    pub(crate) async fn running_stream_with(
        settings: CallSettings,
        tweak: impl FnOnce(&mut PolicySnapshot),
    ) -> Self {
        let fixture = Self::built(settings, ExchangePattern::Channel, |policy| {
            streaming_policy(policy);
            tweak(policy);
        })
        .await;
        fixture.enqueue().await;
        fixture.claim("claim-1").await;
        fixture.backend.take_calls();
        fixture
    }

    /// A call whose attempt a responder claimed and still holds.
    pub(crate) async fn running(settings: CallSettings) -> Self {
        Self::running_with(settings, |_policy| {}).await
    }

    /// A call admitted under revision 1 of `contract`, which is the only revision the node holds.
    pub(crate) async fn admitted_under(contract: &str) -> Self {
        let fixture = Self::built_under(
            contract,
            CallSettings::default(),
            ExchangePattern::RequestResponse,
            |_policy| {},
        )
        .await;
        fixture.backend.take_calls();
        fixture
    }

    /// A running call whose policy snapshot `tweak` changed before the call was admitted.
    pub(crate) async fn running_with(
        settings: CallSettings,
        tweak: impl FnOnce(&mut PolicySnapshot),
    ) -> Self {
        let fixture = Self::new_with(settings, tweak).await;
        fixture.enqueue().await;
        fixture.claim("claim-1").await;
        fixture.backend.take_calls();
        fixture
    }

    /// A call other than the fixture's, admitted already, is queued in the group of the fixture and claimed by
    /// its responder, so that it is running.
    pub(crate) async fn run_another(&self, call_id: CallId) {
        self.backend
            .dispatch(
                &call_id,
                DispatchSpec {
                    prefer: None,
                    target: Target::Group {
                        span_id: ostrel_backend::types::SpanId::from_nonzero(
                            std::num::NonZeroU64::MIN,
                        ),
                        branch: Branch::Unicast,
                        group: group(),
                    },
                    attempt: AttemptNumber::FIRST,
                    queue_expires_at: self.deadline,
                    avoid_session: None,
                    collect: None,
                },
            )
            .await
            .expect("the other call is queued");
        let claimed = self
            .backend
            .claim_invocations(ClaimRequest {
                claim_id: ClaimId::try_from(format!("claim-other-{call_id}"))
                    .expect("the test claim id is not empty"),
                reg_id: self.reg_id,
                session_id: self.session.clone(),
                node_id: self.node_id,
                max: 1,
                lease_ttl: Duration::from_secs(30),
                continuation: None,
            })
            .await
            .expect("the test claim is answered");
        assert_eq!(
            claimed.invocations.len(),
            1,
            "the responder claims the other call"
        );
    }

    /// A call other than the fixture's, admitted already, is run by a responder of its own op and completed
    /// `OK` with `response`, so that the Backend keeps its result.
    pub(crate) async fn complete_another(&self, call_id: CallId, response: &'static [u8]) {
        let op = self
            .backend
            .admitted_call(&call_id)
            .expect("the call was admitted")
            .op;
        let session =
            SessionId::try_from("session-completer").expect("the session id is not empty");
        let reg_id = RegId::generate();
        let node_id = NodeId::generate();
        self.backend
            .register(Registration {
                reg_id,
                client_id: "orders-app".to_owned(),
                session_id: session.clone(),
                node_id,
                group: group(),
                ops: vec![op],
                capacity: 1,
                labels: BTreeMap::new(),
                lease_ttl: Duration::from_secs(600),
                sdk: None,
            })
            .await
            .expect("the completing registration is accepted");
        self.backend
            .dispatch(
                &call_id,
                DispatchSpec {
                    prefer: None,
                    target: Target::Group {
                        span_id: ostrel_backend::types::SpanId::from_nonzero(
                            std::num::NonZeroU64::MIN,
                        ),
                        branch: Branch::Unicast,
                        group: group(),
                    },
                    attempt: AttemptNumber::FIRST,
                    queue_expires_at: self.deadline,
                    avoid_session: None,
                    collect: None,
                },
            )
            .await
            .expect("the call is queued");
        let claimed = self
            .backend
            .claim_invocations(ClaimRequest {
                claim_id: ClaimId::try_from("claim-completer")
                    .expect("the test claim id is not empty"),
                reg_id,
                session_id: session,
                node_id,
                max: 1,
                lease_ttl: Duration::from_secs(30),
                continuation: None,
            })
            .await
            .expect("the test claim is answered");
        assert_eq!(
            claimed.invocations.len(),
            1,
            "the responder claims the call"
        );
        self.backend
            .complete(
                &AttemptRef {
                    call_id,
                    branch: Branch::Unicast,
                    attempt: AttemptNumber::FIRST,
                },
                ostrel_backend::types::AttemptResult::Ok {
                    result: Bytes::from_static(response),
                },
                ostrel_backend::types::Next::Final,
            )
            .await
            .expect("the other call is completed");
        self.backend.take_calls();
    }

    /// The responder of the fixture claims the one invocation that waits for it, with a lease of 30 s.
    pub(crate) async fn claim(&self, claim_id: &str) {
        let invocations = self
            .backend
            .claim_invocations(ClaimRequest {
                claim_id: ClaimId::try_from(claim_id).expect("the test claim id is not empty"),
                reg_id: self.reg_id,
                session_id: self.session.clone(),
                node_id: self.node_id,
                max: 1,
                lease_ttl: Duration::from_secs(30),
                continuation: None,
            })
            .await
            .expect("the test claim is answered");
        assert_eq!(
            invocations.invocations.len(),
            1,
            "the responder claims the queued invocation"
        );
    }

    /// The attempt `number` of the call.
    pub(crate) fn attempt_number(&self, number: u32) -> AttemptRef {
        AttemptRef {
            call_id: self.call_id,
            branch: Branch::Unicast,
            attempt: AttemptNumber::try_from(number).expect("a test attempt number is not zero"),
        }
    }

    /// The entry of `kind` about the call, while the expiry index holds one.
    pub(crate) fn call_entry(&self, kind: ExpiryKind) -> Option<(ExpiryId, Ts)> {
        self.backend
            .expiry_entry(kind, &ExpirySubject::Call(self.call_id))
    }

    /// The entry of `kind` about the call's attempt, while the expiry index holds one.
    pub(crate) fn attempt_entry(&self, kind: ExpiryKind) -> Option<(ExpiryId, Ts)> {
        self.backend
            .expiry_entry(kind, &ExpirySubject::Attempt(self.attempt.clone()))
    }

    /// The call's record, as every node reads it.
    pub(crate) async fn record(&self) -> CallRecord {
        self.backend
            .call(&self.call_id)
            .await
            .expect("the fake Backend answers the record")
            .expect("the test call has a record")
    }

    async fn new(settings: CallSettings) -> Self {
        Self::new_with(settings, |_policy| {}).await
    }

    async fn new_with(settings: CallSettings, tweak: impl FnOnce(&mut PolicySnapshot)) -> Self {
        Self::built(settings, ExchangePattern::RequestResponse, tweak).await
    }

    async fn built(
        settings: CallSettings,
        pattern: ExchangePattern,
        tweak: impl FnOnce(&mut PolicySnapshot),
    ) -> Self {
        Self::built_under(ORDERS_CONTRACT, settings, pattern, tweak).await
    }

    /// A call whose attempt a responder claimed and still holds, as `change` made it before the Backend admitted
    /// it.
    pub(crate) async fn running_admitting(
        contract: &str,
        settings: CallSettings,
        pattern: ExchangePattern,
        change: impl FnOnce(&mut NewCall),
    ) -> Self {
        let fixture = Self::built_admitting(contract, settings, pattern, change).await;
        fixture.enqueue().await;
        fixture.claim("claim-1").await;
        fixture.backend.take_calls();
        fixture
    }

    async fn built_under(
        contract: &str,
        settings: CallSettings,
        pattern: ExchangePattern,
        tweak: impl FnOnce(&mut PolicySnapshot),
    ) -> Self {
        Self::built_admitting(contract, settings, pattern, |call| {
            if let Some(policy) = call.record.policy.as_mut() {
                tweak(policy);
            }
        })
        .await
    }

    async fn built_admitting(
        contract: &str,
        settings: CallSettings,
        pattern: ExchangePattern,
        change: impl FnOnce(&mut NewCall),
    ) -> Self {
        let clock = backend_clock();
        let backend = FakeBackend::new(Arc::clone(&clock));
        backend.store_revision(orders_revision(contract, 1));
        let latest = synced_revisions(&backend).await;
        let session = SessionId::try_from("session-1").expect("the test session id is not empty");
        let node_id = NodeId::generate();
        let reg_id = RegId::generate();
        backend
            .register(Registration {
                reg_id,
                client_id: "orders-app".to_owned(),
                session_id: session.clone(),
                node_id,
                group: group(),
                ops: vec![op(CREATE)],
                capacity: 1,
                labels: BTreeMap::new(),
                lease_ttl: Duration::from_secs(600),
                sdk: None,
            })
            .await
            .expect("the test registration is accepted");
        let mut call = new_call(settings, clock.now());
        call.record.exchange_pattern = pattern.into();
        change(&mut call);
        let call_id = call.call_id;
        let deadline = ostrel_backend::instant_after(clock.now(), call.timeout)
            .expect("the test deadline stays in range");
        backend
            .admit(call)
            .await
            .expect("the test call is admitted");
        Self {
            backend,
            latest,
            clock,
            call_id,
            deadline,
            attempt: AttemptRef {
                call_id,
                branch: Branch::Unicast,
                attempt: AttemptNumber::FIRST,
            },
            session,
            node_id,
            reg_id,
        }
    }

    async fn enqueue(&self) {
        self.backend
            .dispatch(
                &self.call_id,
                DispatchSpec {
                    prefer: None,
                    target: Target::Group {
                        span_id: ostrel_backend::types::SpanId::from_nonzero(
                            std::num::NonZeroU64::MIN,
                        ),
                        branch: Branch::Unicast,
                        group: group(),
                    },
                    attempt: AttemptNumber::FIRST,
                    queue_expires_at: self.deadline,
                    avoid_session: None,
                    collect: None,
                },
            )
            .await
            .expect("the test call is queued");
    }
}

/// A Broadcast of `Create` to `eu` and `us`, collected `ALL`, whose branches a Session of each group claimed.
pub(crate) struct BroadcastFixture {
    pub(crate) backend: FakeBackend,
    pub(crate) latest: Arc<LatestRevisions>,
    pub(crate) clock: Arc<ManualClock>,
    pub(crate) call_id: CallId,
    pub(crate) deadline: Ts,
}

impl BroadcastFixture {
    /// Both branches running, for a call whose policy snapshot `tweak` changed before it was admitted.
    pub(crate) async fn running(
        settings: CallSettings,
        tweak: impl FnOnce(&mut PolicySnapshot),
    ) -> Self {
        Self::running_in(&["eu", "us"], settings, tweak).await
    }

    /// Every branch running, one per group in the order given, which is the order of the dispatch.
    pub(crate) async fn running_in(
        groups: &[&str],
        settings: CallSettings,
        tweak: impl FnOnce(&mut PolicySnapshot),
    ) -> Self {
        Self::running_under(ORDERS_CONTRACT, groups, settings, tweak).await
    }

    /// As [`Self::running_in`], for a call whose op is of `contract`.
    pub(crate) async fn running_under(
        contract: &str,
        groups: &[&str],
        settings: CallSettings,
        tweak: impl FnOnce(&mut PolicySnapshot),
    ) -> Self {
        let clock = backend_clock();
        let backend = FakeBackend::new(Arc::clone(&clock));
        backend.store_revision(orders_revision(contract, 1));
        let latest = synced_revisions(&backend).await;
        let mut call = new_call(settings, clock.now());
        if let Some(policy) = call.record.policy.as_mut() {
            policy.dispatch = Dispatch::Broadcast.into();
            tweak(policy);
        }
        let call_id = call.call_id;
        let deadline = ostrel_backend::instant_after(clock.now(), call.timeout)
            .expect("the test deadline stays in range");
        backend
            .admit(call)
            .await
            .expect("the test call is admitted");
        backend
            .dispatch(
                &call_id,
                DispatchSpec {
                    prefer: None,
                    target: Target::Broadcast {
                        branches: branch_targets(
                            groups.iter().map(|name| group_named(name)).collect(),
                        ),
                    },
                    attempt: AttemptNumber::FIRST,
                    queue_expires_at: deadline,
                    avoid_session: None,
                    collect: Some(CollectRule::All),
                },
            )
            .await
            .expect("the test Broadcast is queued");
        for name in groups.iter().copied() {
            let session = Self::session(name);
            let reg_id = RegId::generate();
            backend
                .register(Registration {
                    reg_id,
                    client_id: "orders-app".to_owned(),
                    session_id: session.clone(),
                    node_id: NodeId::generate(),
                    group: group_named(name),
                    ops: vec![op(CREATE)],
                    capacity: 1,
                    labels: BTreeMap::new(),
                    lease_ttl: Duration::from_secs(600),
                    sdk: None,
                })
                .await
                .expect("the test registration is accepted");
            let claimed = backend
                .claim_invocations(ClaimRequest {
                    claim_id: ClaimId::try_from(format!("claim-{name}"))
                        .expect("the test claim id is not empty"),
                    reg_id,
                    session_id: session,
                    node_id: NodeId::generate(),
                    max: 1,
                    lease_ttl: Duration::from_secs(30),
                    continuation: None,
                })
                .await
                .expect("the test claim is answered");
            assert_eq!(
                claimed.invocations.len(),
                1,
                "the Session of {name} claims its own branch"
            );
        }
        backend.take_calls();
        Self {
            backend,
            latest,
            clock,
            call_id,
            deadline,
        }
    }

    /// The Session of the group's responder.
    pub(crate) fn session(group: &str) -> SessionId {
        SessionId::try_from(format!("session-{group}")).expect("the test session id is not empty")
    }

    /// The attempt `number` of the branch of `group`.
    pub(crate) fn attempt(&self, group: &str, number: u32) -> AttemptRef {
        AttemptRef {
            call_id: self.call_id,
            branch: Branch::Group(group_named(group)),
            attempt: AttemptNumber::try_from(number).expect("a test attempt number is not zero"),
        }
    }

    /// The call's record, as every node reads it.
    pub(crate) async fn record(&self) -> CallRecord {
        self.backend
            .call(&self.call_id)
            .await
            .expect("the fake Backend answers the record")
            .expect("the test call has a record")
    }

    /// The branch of `group`, as the Backend records it.
    pub(crate) async fn branch(&self, group: &str) -> BranchRecord {
        self.record()
            .await
            .branches
            .into_iter()
            .find(|branch| branch.branch == Branch::Group(group_named(group)))
            .expect("the record has the branch")
    }

    /// What of the branch of `group` a continuation that touches another branch would change: its state, its
    /// current attempt, its retries and redeliveries, and whether its attempts are live and not stopping.
    pub(crate) async fn standing(&self, group: &str) -> (CallState, u32, u32, u32, bool) {
        let branch = self.branch(group).await;
        (
            branch.state,
            branch.current_attempt.get(),
            branch.retries,
            branch.redeliveries,
            branch
                .attempts
                .iter()
                .all(|made| made.ended_at.is_none() && made.stopping.is_none()),
        )
    }

    /// The attempt-lease entry of the attempt, while the expiry index holds one.
    pub(crate) fn lease_entry(&self, attempt: &AttemptRef) -> Option<(ExpiryId, Ts)> {
        self.entry_of(ExpiryKind::AttemptLease, attempt)
    }

    pub(crate) fn entry_of(
        &self,
        kind: ExpiryKind,
        attempt: &AttemptRef,
    ) -> Option<(ExpiryId, Ts)> {
        self.backend
            .expiry_entry(kind, &ExpirySubject::Attempt(attempt.clone()))
    }
}

/// What the branch that was not touched looks like: running its first attempt, never retried or redelivered.
pub(crate) const UNTOUCHED_BRANCH: (CallState, u32, u32, u32, bool) =
    (CallState::Running, 1, 0, 0, true);

pub(crate) fn group_named(name: &str) -> GroupName {
    name.parse().expect("the test group name is valid")
}

/// The policy of an `AT_LEAST_ONCE` op that allows `max_redeliveries` redeliveries.
pub(crate) fn at_least_once(max_redeliveries: u32) -> impl FnOnce(&mut PolicySnapshot) {
    move |policy| {
        policy.delivery = Delivery::AtLeastOnce.into();
        policy.max_redeliveries = max_redeliveries;
    }
}

/// The policy of an op that retries the outcomes of `retry_on` up to `max_attempts` attempts, waiting one
/// second, then two, and so on, without jitter.
pub(crate) fn retrying(
    max_attempts: u32,
    retry_on: &[RetryOn],
) -> impl FnOnce(&mut PolicySnapshot) + '_ {
    move |policy| {
        policy.retry = Some(policy_snapshot::Retry {
            max_attempts,
            backoff: Some(policy_snapshot::Backoff {
                initial_ms: 1000,
                multiplier: 2.0,
                max_ms: 30_000,
                jitter: Jitter::None.into(),
            }),
            retry_on: retry_on.iter().map(|value| i32::from(*value)).collect(),
            prefer_different_responder: false,
        });
    }
}

/// The policy of an op whose backoff is fully jittered, so that the draw alone decides each retry's delay.
pub(crate) fn jittered_fully(policy: &mut PolicySnapshot) {
    let backoff = policy
        .retry
        .as_mut()
        .and_then(|retry| retry.backoff.as_mut())
        .expect("the test policy retries with a backoff");
    backoff.jitter = Jitter::Full.into();
}

/// The delay the draw `A_QUARTER_SECOND` gives the first retry of a fully jittered backoff.
const QUARTER_SECOND_MICROS: u64 = 250_000;

/// A backoff draw that always answers a quarter of a second, which no production draw answers twice.
pub(crate) const A_QUARTER_SECOND: crate::retry_decision::BackoffDraw<'static> =
    crate::retry_decision::BackoffDraw {
        below: &|_bound| QUARTER_SECOND_MICROS,
    };

/// The retry time of the first retry of an attempt that ended at `ended_at`, under `A_QUARTER_SECOND`.
pub(crate) fn a_quarter_second_after(ended_at: Ts) -> Ts {
    let delay = i64::try_from(QUARTER_SECOND_MICROS).expect("a quarter of a second fits");
    Ts::try_from(ended_at.unix_micros() + delay).expect("the test instant is valid")
}

/// The one group the lifecycle fixtures serve `Create` from.
pub(crate) fn group() -> GroupName {
    "eu".parse().expect("the test group name is valid")
}

/// A call of `Create` as the Backend stores it, admitted at `admitted_at` with `settings`.
pub(crate) fn new_call(settings: CallSettings, _admitted_at: Ts) -> NewCall {
    let call_id = CallId::generate();
    NewCall {
        forwarded_token: None,
        call_id,
        op: op(CREATE),
        record: CallRecordInit {
            call_id: call_id.to_string(),
            op_id: CREATE.to_owned(),
            contract: "acme.orders.v1".to_owned(),
            revision: 1,
            exchange_pattern: ExchangePattern::RequestResponse.into(),
            client_id: CALLING_CLIENT.to_owned(),
            scope: CALLING_SCOPE.to_owned(),
            policy: Some(PolicySnapshot {
                dispatch: Dispatch::Unicast.into(),
                timeout_ms: milliseconds(settings.timeout),
                result_retention_ms: milliseconds(settings.result_retention),
                group_selection: Some(policy_snapshot::GroupSelection {
                    prefer_instance_labels: std::collections::HashMap::new(),
                    prefer_instance_wait_ms: 0,
                    mode: group_selection::Mode::Any.into(),
                    preferred: Vec::new(),
                    target: None,
                }),
                ..PolicySnapshot::default()
            }),
            stop_grace_ms: settings.stop_grace.map_or(0, milliseconds),
            trace: Some(TraceContext {
                traceparent: format!("00-{CALL_TRACE_ID}-00f067aa0ba902b7-01"),
                ..TraceContext::default()
            }),
            ..CallRecordInit::default()
        },
        timeout: settings.timeout,
        dispatch_grace: Duration::from_secs(5),
        dedup: None,
        quotas: Vec::new(),
        span_id: ostrel_backend::types::SpanId::try_from([1; 8]).unwrap(),
    }
}

fn milliseconds(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).expect("a test duration fits in milliseconds")
}

/// A manual clock whose sleepers do not wait for a test to move it: a sleep ends when the runtime's paused timer
/// finds nothing else to run, and moves the clock to its instant, so that a test of something that waits runs
/// through the wait and reads, on the clock, how long it took. A task racing the sleep gets to run first. Needs
/// the runtime's paused time.
#[derive(Debug)]
pub(crate) struct AutoClock(ManualClock);

impl AutoClock {
    pub(crate) fn new(start: Ts) -> Self {
        Self(ManualClock::new(start))
    }
}

impl std::ops::Deref for AutoClock {
    type Target = ManualClock;

    fn deref(&self) -> &ManualClock {
        &self.0
    }
}

impl Clock for AutoClock {
    fn now(&self) -> Ts {
        self.0.now()
    }

    fn sleep_until(&self, until: Ts) -> ostrel_backend::Sleep<'_> {
        Box::pin(async move {
            let ahead = until
                .unix_micros()
                .saturating_sub(self.0.now().unix_micros());
            let Ok(micros) = u64::try_from(ahead) else {
                return;
            };
            if micros == 0 {
                return;
            }
            tokio::time::sleep(Duration::from_micros(micros)).await;
            if until > self.0.now() {
                self.0
                    .set(until)
                    .expect("the clock moves forward to the instant");
            }
        })
    }
}

/// A clock whose wall time is behind its floored time, as a host's wall clock stepped back leaves it: it never
/// moves and never wakes a sleeper.
pub(crate) struct SteppedBackClock {
    pub(crate) floored: Ts,
    pub(crate) wall: Ts,
}

impl Clock for SteppedBackClock {
    fn now(&self) -> Ts {
        self.floored
    }

    fn wall_now(&self) -> Ts {
        self.wall
    }

    fn sleep_until(&self, _until: Ts) -> ostrel_backend::Sleep<'_> {
        Box::pin(std::future::pending())
    }
}

pub(crate) fn auto_local_clock() -> Arc<AutoClock> {
    Arc::new(AutoClock::new(
        Ts::try_from(LOCAL_START_MICROS).expect("test time is valid"),
    ))
}

/// Yields until exactly one task waits on `clock`, which is when a loop that waits on the clock has reached
/// its wait, whether its first or the one after a pass. Nothing but the clock can end the wait, so the yields
/// are a failure bound that says what never happened, and not a duration anything is ordered by.
pub(crate) async fn until_waiting_on(clock: &ManualClock, who: &str) {
    for _ in 0..10_000 {
        if clock.sleepers() == 1 {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("{who} never waited on the clock it was given");
}

/// A local clock whose monotonic reading moves on its own, apart from the wall reading a step of the host's
/// clock moves: what a window counted as a span must follow is [`SteppedClock::pass`], and a step of the wall
/// is [`SteppedClock::step_wall`].
pub(crate) struct SteppedClock {
    wall: ManualClock,
    monotonic_micros: std::sync::atomic::AtomicU64,
}

impl SteppedClock {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            wall: ManualClock::new(Ts::try_from(LOCAL_START_MICROS).expect("test time is valid")),
            monotonic_micros: std::sync::atomic::AtomicU64::new(0),
        })
    }

    /// The manual clock of the wall reading, which a loop's waits are made on.
    pub(crate) fn wall(&self) -> &ManualClock {
        &self.wall
    }

    /// Time passes: both readings move by `by`.
    pub(crate) fn pass(&self, by: Duration) {
        self.step_wall(by);
        self.monotonic_micros.fetch_add(
            u64::try_from(by.as_micros()).expect("the test span fits"),
            std::sync::atomic::Ordering::SeqCst,
        );
    }

    /// The host's wall clock steps by `by`; the monotonic reading does not move.
    pub(crate) fn step_wall(&self, by: Duration) {
        self.wall
            .advance(by)
            .expect("the test clock stays in range");
    }

    /// Only the monotonic reading moves by `by`: the wall clock was stepped back as far as time passed.
    pub(crate) fn pass_monotonic_only(&self, by: Duration) {
        self.monotonic_micros.fetch_add(
            u64::try_from(by.as_micros()).expect("the test span fits"),
            std::sync::atomic::Ordering::SeqCst,
        );
    }
}

impl Clock for SteppedClock {
    fn now(&self) -> Ts {
        self.wall.now()
    }

    fn monotonic_now(&self) -> Duration {
        Duration::from_micros(
            self.monotonic_micros
                .load(std::sync::atomic::Ordering::SeqCst),
        )
    }

    fn sleep_until(&self, until: Ts) -> ostrel_backend::Sleep<'_> {
        self.wall.sleep_until(until)
    }
}

pub(crate) fn local_clock() -> Arc<ManualClock> {
    Arc::new(ManualClock::new(
        Ts::try_from(LOCAL_START_MICROS).expect("test time is valid"),
    ))
}

/// The Backend's clock, `BACKEND_AHEAD` of a node clock started now.
pub(crate) fn backend_clock() -> Arc<ManualClock> {
    let clock = local_clock();
    clock
        .advance(BACKEND_AHEAD)
        .expect("test time stays in range");
    clock
}

pub(crate) fn system_time(ts: Ts) -> SystemTime {
    crate::node_clock::system_time(ts)
}

/// What a subscription holds right now: an inbox is filled synchronously by the notify that publishes, so this
/// reads a settled state and waits on nothing.
pub(crate) fn event_now(
    events: &mut ostrel_backend::types::EventStream,
) -> std::task::Poll<Option<ostrel_backend::types::Event>> {
    events
        .as_mut()
        .poll_next(&mut std::task::Context::from_waker(std::task::Waker::noop()))
}

/// The next event of a subscription, or `None` once the Backend ended it. A subscription with nothing to
/// deliver stays pending, which tests bound with the clock.
pub(crate) async fn next_event(
    events: &mut ostrel_backend::types::EventStream,
) -> Option<ostrel_backend::types::Event> {
    std::future::poll_fn(|context| events.as_mut().poll_next(context)).await
}

/// Tracing caches whether a callsite is enabled from the first thread that reaches it, and with one logger
/// alive that is the logger of that thread alone: a thread of another test that has none would cache
/// "disabled" for every test of the process. A logger every thread has, which writes nothing, keeps every
/// callsite enabled, so that the logger a test sets for its own thread sees what it should.
fn enable_every_callsite_for_every_thread() {
    static INSTALLED: std::sync::Once = std::sync::Once::new();
    INSTALLED.call_once(|| {
        tracing::subscriber::set_global_default(tracing_subscriber::registry())
            .expect("no other logger is the default of the process");
    });
}

/// Makes `subscriber` the logger of the current thread until the guard is dropped.
pub(crate) fn set_logger(
    subscriber: impl tracing::Subscriber + Send + Sync + 'static,
) -> tracing::subscriber::DefaultGuard {
    enable_every_callsite_for_every_thread();
    tracing::subscriber::set_default(subscriber)
}

/// Runs `run` with `subscriber` as the logger of the current thread.
pub(crate) fn with_logger<T>(
    subscriber: impl tracing::Subscriber + Send + Sync + 'static,
    run: impl FnOnce() -> T,
) -> T {
    enable_every_callsite_for_every_thread();
    tracing::subscriber::with_default(subscriber, run)
}

/// What a test's logger wrote.
#[derive(Clone, Default)]
pub(crate) struct Logs(Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Logs {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl tracing_subscriber::fmt::MakeWriter<'_> for Logs {
    type Writer = Self;

    fn make_writer(&self) -> Self {
        self.clone()
    }
}

impl Logs {
    pub(crate) fn line_with(&self, message: &str) -> Option<String> {
        self.lines_with(message).into_iter().next()
    }

    pub(crate) fn lines_with(&self, message: &str) -> Vec<String> {
        let bytes = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        String::from_utf8_lossy(&bytes)
            .lines()
            .filter(|line| line.contains(message))
            .map(str::to_owned)
            .collect()
    }
}

/// A logger for the thread that holds the guard, which is the one thread a `current_thread` test runs on.
pub(crate) fn logging() -> (Logs, tracing::subscriber::DefaultGuard) {
    let logs = Logs::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(logs.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::TRACE)
        .finish();
    (logs, set_logger(subscriber))
}

/// The trace the sample call of [`new_call`] is in, as the lines of its timers and waiters carry it: the trace it was
/// admitted into and the id of the call's own span that the Backend stored.
pub(crate) async fn trace_of_the_sample_call(
    backend: &FakeBackend,
    call_id: CallId,
) -> crate::call_log::LogTrace {
    let record = backend
        .call(&call_id)
        .await
        .expect("the fake Backend answers the record")
        .expect("the test call has a record");
    crate::call_log::LogTrace {
        trace_id: crate::trace_context::TraceId::from_traceparent(&format!(
            "00-{CALL_TRACE_ID}-00f067aa0ba902b7-01"
        ))
        .expect("the sample trace is valid"),
        call_span: record.span_id,
    }
}

#[cfg(test)]
#[path = "test_support_test.rs"]
mod test_support_test;

/// How long a test may hold its thread before the watchdog ends the process. Reached only by a test that
/// hangs: a test that finishes never waits on it.
const HANG_BOUND: Duration = Duration::from_secs(30);

/// Ends a test that never gives its thread back, which no timeout of a paused runtime can: such a timeout only
/// fires once the runtime idles. The thread it starts waits for the test to drop the guard, and once the bound
/// of real time has passed says what hung and ends the process, so the test fails instead of hanging.
pub(crate) struct Watchdog {
    done: mpsc::Sender<()>,
}

impl Watchdog {
    pub(crate) fn watch(what: &'static str) -> Self {
        Self::reporting_to(what, HANG_BOUND, |report| {
            drop(writeln!(std::io::stderr(), "{report}"));
            std::process::abort();
        })
    }

    pub(crate) fn reporting_to(
        what: &'static str,
        bound: Duration,
        report: impl FnOnce(String) + Send + 'static,
    ) -> Self {
        let (done, finished) = mpsc::channel();
        std::thread::spawn(move || {
            if finished.recv_timeout(bound) == Err(mpsc::RecvTimeoutError::Timeout) {
                report(format!(
                    "{what} did not give its thread back within {bound:?} of real time"
                ));
            }
        });
        Self { done }
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        self.done.send(()).unwrap_or(());
    }
}

/// The groups of a Broadcast target, each with the id of the span `SpanIdDraw` gives a draw that answers zero.
pub(crate) fn branch_targets(groups: Vec<GroupName>) -> Vec<BranchTarget> {
    groups
        .into_iter()
        .map(|group| BranchTarget {
            group,
            span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
        })
        .collect()
}

/// How a test's node selects a group again for an invocation nobody claimed: the first candidate, a claim grace
/// of five seconds after the Backend's time.
pub(crate) fn reselecting_the_first() -> Reselection<'static> {
    Reselection::new(
        &GroupDraw { below: &|_bound| 0 },
        Duration::from_secs(5),
        asking_node(),
    )
}

/// A node whose payloads are not encrypted, for tests of what a stream does besides sealing its items.
pub(crate) struct PlainSealing {
    seal: Arc<crate::payload_seal::PayloadSeal>,
    clock: NodeClock,
}

impl PlainSealing {
    pub(crate) async fn new() -> Self {
        Self::sealing_by(Arc::new(crate::payload_seal::PayloadSeal::disabled())).await
    }

    /// A node that seals by `seal`, for the items of an op that encrypts its payloads.
    pub(crate) async fn sealing_by(seal: Arc<crate::payload_seal::PayloadSeal>) -> Self {
        let backend = FakeBackend::new(backend_clock());
        let clock = NodeClock::sync(auto_local_clock() as Arc<dyn Clock>, &backend)
            .await
            .expect("the fake Backend answers its time");
        Self { seal, clock }
    }

    pub(crate) fn sealer(&self) -> crate::stream_seal::StreamSealer<'_> {
        crate::stream_seal::StreamSealer::new(&self.seal, &self.clock)
    }
}

/// The place of the items of a call whose op does not encrypt its payloads.
pub(crate) fn plain_place(call_id: CallId) -> crate::stream_seal::ChannelPlace {
    crate::stream_seal::ChannelPlace {
        call_id,
        op: op("acme.feed.v1.Feed/Chat"),
        tenant: "acme".to_owned(),
        encrypt_payloads: false,
        deadline: backend_clock().now(),
    }
}

/// Every use case answers that it is not used, except the ones a test programs.
pub(crate) fn unused_calls() -> crate::call_use_cases::CallUseCases {
    crate::call_use_cases::CallUseCases {
        admit: Arc::new(|_| unreachable!("the conversation admits nothing")),
        attach: Arc::new(|_, _, _, _, _| unreachable!("the conversation attaches nothing")),
        watch: Arc::new(|call_id| {
            Box::pin(async move { crate::attachments::CallWatch::unwatched(call_id) })
        }),
        poll: Arc::new(|_| unreachable!("the poll is programmed")),
        poll_branches: Arc::new(|_, _| unreachable!("the poll with branches is programmed")),
        poll_progress: Arc::new(|_| unreachable!("the poll with progress is programmed")),
        look_up: Arc::new(|_, _, _| unreachable!("the conversation looks nothing up")),
        look_up_after_cancel: Arc::new(|_, _, _| unreachable!("no lookup after a cancel")),
        cancel: Arc::new(|_, _, _, _, _| unreachable!("the cancel is programmed")),
        cancel_unruled: Arc::new(|_, _, _| unreachable!("the unruled cancel is programmed")),
        cancel_on: Arc::new(|_, _, _, _| unreachable!("the conversation cancels on no listener")),
        cancel_by_key: Arc::new(|_, _, _, _, _| unreachable!("the conversation cancels no key")),
        append_item: Arc::new(|_, _, _| unreachable!("the conversation appends nothing")),
        append_end: Arc::new(|_, _| unreachable!("the conversation appends nothing")),
        grant_credits: Arc::new(|_, _, _| unreachable!("the conversation grants nothing")),
        read_stream: Arc::new(|_| unreachable!("the conversation reads no stream")),
        tell_credits: Arc::new(|_| unreachable!("the conversation tells no credits")),
        interrupt_stream: Arc::new(|_, _| unreachable!("the conversation interrupts no stream")),
        end_stream_violating: Arc::new(|_, _| unreachable!("the conversation ends no stream")),
        count_stream_item: Arc::new(|_, _| unreachable!("the conversation counts no item")),
    }
}

/// The deadline a call of the test has when its admission happens at the time the Backend clock of the test starts
/// at.
pub(crate) trait StartDeadline {
    fn deadline(&self) -> Ts;
}

impl StartDeadline for NewCall {
    fn deadline(&self) -> Ts {
        ostrel_backend::instant_after(backend_clock().now(), self.timeout)
            .expect("the test deadline stays in range")
    }
}

/// What the Backend answers to `call` made at the time the Backend clock of the test starts at.
pub(crate) fn admission_of(call: &NewCall, made: Made) -> Admission {
    let admitted_at = backend_clock().now();
    Admission::Admitted {
        call_id: call.call_id,
        made,
        admitted_at,
        deadline: call.deadline(),
    }
}
