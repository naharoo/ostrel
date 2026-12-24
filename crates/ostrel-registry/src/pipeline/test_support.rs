//! A cluster, principals and pushes shared by the push pipeline tests.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use ostrel_auth::cel::{AttributeValue, Attributes, CelCompiler, CelLimits};
use ostrel_backend::ManualClock;
use ostrel_config::ClusterConfig;
use ostrel_values::Ts;

use super::{ContractPipeline, ControlPrincipal, ControlRole, PushMode, PushRequest};
use crate::ContractRules;
use crate::contract_descriptor::test_support::orders_pool;
use crate::op_policy::ClusterPolicy;

/// Listener `internal` (grpc) serves `internal`, `public` (http) serves `public`. Team `acme` owns `acme.`,
/// team `orders` owns `acme.orders.`; `acme.broken.` has an ownership rule that fails to evaluate.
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
registry:
  ownership:
    - prefix: "acme."
      allow: "'team-acme' in control.groups"
    - prefix: "acme.orders."
      allow: "'team-orders' in control.groups"
    - prefix: "acme.broken."
      allow: "control.missing == 'x'"
"#;

pub(crate) fn config() -> ClusterConfig {
    ClusterConfig::from_yaml(CLUSTER_YAML).expect("test config parses")
}

pub(crate) fn cel_compiler() -> CelCompiler {
    CelCompiler::new(
        CelLimits::new(4096, 100_000, Duration::from_hours(1)).expect("test limits are valid"),
    )
}

pub(crate) fn rules_of(config: &ClusterConfig) -> Arc<ContractRules> {
    Arc::new(ContractRules::new(
        ClusterPolicy::from_config(config).expect("test cluster policy is valid"),
        cel_compiler(),
        config.listeners.clone(),
        config.quotas.clone(),
    ))
}

/// [`rules_of`] for a cluster that has a payload encryption provider.
pub(crate) fn encrypting_rules_of(config: &ClusterConfig) -> Arc<ContractRules> {
    Arc::new(
        ContractRules::new(
            ClusterPolicy::from_config(config).expect("test cluster policy is valid"),
            cel_compiler(),
            config.listeners.clone(),
            config.quotas.clone(),
        )
        .with_payload_encryption(true),
    )
}

pub(crate) fn rules() -> Arc<ContractRules> {
    rules_of(&config())
}

pub(crate) fn pipeline() -> ContractPipeline {
    let config = config();
    ContractPipeline::new(
        rules_of(&config),
        &config.registry.ownership,
        Arc::new(ManualClock::new(Ts::UNIX_EPOCH)),
    )
    .expect("test ownership rules compile")
}

fn principal(subject: &str, groups: &[&str], role: Option<ControlRole>) -> ControlPrincipal {
    let mut control = Attributes::default();
    control.insert(
        "groups".to_owned(),
        AttributeValue::StringList(groups.iter().map(|group| (*group).to_owned()).collect()),
    );
    ControlPrincipal {
        subject: subject.to_owned(),
        control,
        role,
    }
}

pub(crate) fn admin() -> ControlPrincipal {
    principal("root", &[], Some(ControlRole::Admin))
}

/// A member of team `orders`, which owns `acme.orders.`.
pub(crate) fn orders_team() -> ControlPrincipal {
    principal("olga", &["team-orders"], Some(ControlRole::Operator))
}

/// A member of team `acme`, which owns `acme.` but not `acme.orders.`.
pub(crate) fn acme_team() -> ControlPrincipal {
    principal("ann", &["team-acme"], Some(ControlRole::Viewer))
}

pub(crate) fn stranger() -> ControlPrincipal {
    principal("sam", &["team-other"], Some(ControlRole::Operator))
}

/// A CI identity of team `orders` that `auth.control.roles` gives no role.
pub(crate) fn orders_ci() -> ControlPrincipal {
    principal("ci-orders", &["team-orders"], None)
}

/// A CI identity of team `other`, which owns nothing, that `auth.control.roles` gives no role.
pub(crate) fn stranger_ci() -> ControlPrincipal {
    principal("ci-other", &["team-other"], None)
}

/// The encoded descriptor set of the `acme.orders.v1` contract `body`, with its dependencies.
pub(crate) fn orders_set(body: &str) -> Bytes {
    Bytes::from(orders_pool(body).encode_to_vec())
}

pub(crate) fn request(body: &str) -> PushRequest {
    PushRequest {
        package: "acme.orders.v1".to_owned(),
        descriptor_set: orders_set(body),
        mode: PushMode::Normal,
    }
}

pub(crate) fn forced(body: &str) -> PushRequest {
    PushRequest {
        mode: PushMode::Force,
        ..request(body)
    }
}

/// One request-response rpc, `Create`.
pub(crate) const V1: &str = r"
message Order { string id = 1; }
message Created { string id = 1; }
service Orders { rpc Create(Order) returns (Created); }
";

/// [`V1`] plus a field and an rpc: compatible with it.
pub(crate) const V1_ADDITIVE: &str = r"
message Order { string id = 1; string note = 2; }
message Created { string id = 1; }
service Orders {
  rpc Create(Order) returns (Created);
  rpc Cancel(Order) returns (Created);
}
";

/// [`V1`] with `Order.id` turned into an `int64`: breaking.
pub(crate) const V1_BREAKING: &str = r"
message Order { int64 id = 1; }
message Created { string id = 1; }
service Orders { rpc Create(Order) returns (Created); }
";

/// [`V1_ADDITIVE`] without rpc `Cancel`.
pub(crate) const V1_WITHOUT_CANCEL: &str = r"
message Order { string id = 1; string note = 2; }
message Created { string id = 1; }
service Orders { rpc Create(Order) returns (Created); }
";
