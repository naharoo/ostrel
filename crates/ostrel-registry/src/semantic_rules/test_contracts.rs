//! The rule tests' contract, and the effective Op Policy of its ops read from their `(ostrel.service_defaults)` and
//! `(ostrel.op)` options the way the registry reads them.

use std::time::Duration;

use ostrel_auth::cel::{CelCompiler, CelLimits};
use ostrel_config::{AuthzDefaults, CapsConfig, OpPolicyDefaults};
use ostrel_gateway_proto::identifiers::OpId;
use prost_reflect::{DescriptorPool, MethodDescriptor};

use super::{SemanticRule, SemanticViolation};
use crate::contract_descriptor::test_support::orders_pool;
use crate::contract_descriptor::{read_op_options, read_service_defaults};
use crate::op_policy::{ClusterPolicy, EffectiveOpPolicy, SourceLayer, Sourced};

/// The messages and rpcs the rule tests share: one rpc per exchange pattern, all in service `Orders`.
pub(crate) const FIXTURE: &str = r"
message Meta {
  string request_id = 1;
  repeated string tags = 2;
  map<string, string> labels = 3;
  int64 sequence = 4;
}
message Request {
  string order_id = 1;
  bytes token = 2;
  int32 i32 = 3;
  int64 i64 = 4;
  uint32 u32 = 5;
  uint64 u64 = 6;
  sint32 s32 = 7;
  sint64 s64 = 8;
  fixed32 f32 = 9;
  fixed64 f64 = 10;
  sfixed32 sf32 = 11;
  sfixed64 sf64 = 12;
  optional int64 optional_sequence = 13;
  bool flag = 14;
  double amount = 15;
  float ratio = 16;
  Kind kind = 17;
  Meta meta = 18;
  repeated string ids = 19;
  map<string, string> attributes = 20;
  repeated Meta history = 21;
  oneof choice { string choice_id = 22; }
}
enum Kind { KIND_UNSPECIFIED = 0; }
message Reply {}
message OrderAlreadyExists {}
message InsufficientStock {}
service Orders {
  rpc Create(Request) returns (Reply);
  rpc Watch(Request) returns (stream Reply);
  rpc Upload(stream Request) returns (Reply);
  rpc Chat(stream Request) returns (stream Reply);
}
";

/// The rpc `method` of service `Orders`.
pub(crate) fn method(pool: &DescriptorPool, method: &str) -> MethodDescriptor {
    pool.get_service_by_name("acme.orders.v1.Orders")
        .expect("test contract has service Orders")
        .methods()
        .find(|candidate| candidate.name() == method)
        .unwrap_or_else(|| panic!("service Orders has rpc {method}"))
}

/// The rpc `name` of [`FIXTURE`].
pub(crate) fn fixture_method(name: &str) -> MethodDescriptor {
    method(&orders_pool(FIXTURE), name)
}

pub(crate) fn cluster_policy() -> ClusterPolicy {
    ClusterPolicy::new(
        &OpPolicyDefaults::default(),
        &AuthzDefaults::default(),
        &[],
        &CapsConfig::default(),
    )
    .expect("the default cluster policy is valid")
}

/// The effective Op Policy of `method` under the default cluster policy.
pub(crate) fn resolve(method: &MethodDescriptor) -> EffectiveOpPolicy {
    let service = method.parent_service();
    let op: OpId = format!("{}/{}", service.full_name(), method.name())
        .parse()
        .expect("test OpId is valid");
    let service_defaults = read_service_defaults(service).expect("test service defaults decode");
    let op_options = read_op_options(method).expect("test op options decode");
    cluster_policy()
        .resolve(&op, Some(&service_defaults), Some(&op_options))
        .expect("test options are valid")
}

pub(crate) fn cel_compiler() -> CelCompiler {
    CelCompiler::new(
        CelLimits::new(4096, 100_000, Duration::from_hours(1)).expect("test limits are valid"),
    )
}

pub(crate) fn from_op<T>(value: T) -> Sourced<T> {
    Sourced::new(value, SourceLayer::Op)
}

/// Each violation as its rule, path and message, so an assertion shows all three.
pub(crate) fn described(violations: &[SemanticViolation]) -> Vec<(SemanticRule, &str, &str)> {
    violations
        .iter()
        .map(|violation| {
            (
                violation.rule,
                violation.path.as_str(),
                violation.message.as_str(),
            )
        })
        .collect()
}
