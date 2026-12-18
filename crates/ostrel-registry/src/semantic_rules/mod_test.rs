use ostrel_config::{ClusterConfig, QuotaConfig};
use prost_reflect::MethodDescriptor;

use super::*;
use crate::contract_descriptor::test_support::orders_pool;
use crate::op_policy::EffectiveOpPolicy;
use crate::semantic_rules::test_contracts::{cel_compiler, described, resolve};

type Described = (SemanticRule, String, String);

/// `internal` accepts user tokens, `public` does not; `open` takes callers nobody identified.
fn listeners() -> Vec<ListenerConfig> {
    ClusterConfig::from_yaml(
        "\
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
    accept_user_auth: false
  - name: open
    kind: http
    bind: 0.0.0.0:7702
    expose: [open]
    require_client_auth: false
",
    )
    .expect("test config parses")
    .listeners
}

/// A cluster quota named `clash` that covers every op.
fn cluster_quotas() -> Vec<QuotaConfig> {
    ClusterConfig::from_yaml(
        "\
cluster:
  name: test
backend:
  kind: memory
listeners:
  - name: internal
    kind: grpc
    bind: 0.0.0.0:7700
    require_client_auth: false
quotas:
  - name: clash
    ops: [\"acme.*\"]
    kind: rate
    key: \"'all'\"
    rate_per_second: 1
    burst: 1
",
    )
    .expect("test config parses")
    .quotas
}

/// A contract with the shared messages and service `Orders` holding `rpcs`.
fn contract(rpcs: &str) -> String {
    format!(
        "message Req {{ string order_id = 1; }}\n\
         message Res {{}}\n\
         message Failure {{}}\n\
         service Orders {{\n{rpcs}\n}}"
    )
}

/// rpc `Create`, request-response, with `(ostrel.op)` set to `options`.
fn unary(options: &str) -> String {
    contract(&format!(
        "rpc Create(Req) returns (Res) {{ option (ostrel.op) = {{ {options} }}; }}"
    ))
}

/// rpc `Watch`, request-stream, with `(ostrel.op)` set to `options`.
fn streaming(options: &str) -> String {
    contract(&format!(
        "rpc Watch(Req) returns (stream Res) {{ option (ostrel.op) = {{ {options} }}; }}"
    ))
}

fn owned(violations: &[SemanticViolation]) -> Vec<Described> {
    described(violations)
        .into_iter()
        .map(|(rule, path, message)| (rule, path.to_owned(), message.to_owned()))
        .collect()
}

/// Checks every rpc of service `Orders`, in declaration order, under the default cluster policy.
fn check(body: &str) -> Result<Vec<SemanticViolation>, SemanticRuleErrors> {
    check_for(body, true)
}

/// [`check`] for a cluster that has, or has no, payload encryption provider.
fn check_for(
    body: &str,
    payload_encryption: bool,
) -> Result<Vec<SemanticViolation>, SemanticRuleErrors> {
    let pool = orders_pool(body);
    let methods: Vec<MethodDescriptor> = pool
        .get_service_by_name("acme.orders.v1.Orders")
        .expect("test contract has service Orders")
        .methods()
        .collect();
    let policies: Vec<EffectiveOpPolicy> = methods.iter().map(resolve).collect();
    let ops: Vec<ResolvedOp<'_>> = methods
        .iter()
        .zip(&policies)
        .map(|(method, policy)| ResolvedOp::new(method, policy))
        .collect();
    let cel = cel_compiler();
    let listeners = listeners();
    SemanticRules::new(&cel, &listeners, &cluster_quotas())
        .with_payload_encryption(payload_encryption)
        .check(&ops)
}

/// The errors and the warnings of `body`.
fn outcome_for(body: &str, payload_encryption: bool) -> (Vec<Described>, Vec<Described>) {
    match check_for(body, payload_encryption) {
        Ok(warnings) => (Vec::new(), owned(&warnings)),
        Err(errors) => (owned(errors.errors()), owned(errors.warnings())),
    }
}

fn violation(rule: SemanticRule, path: &str, message: &str) -> Described {
    (rule, path.to_owned(), message.to_owned())
}

const CREATE: &str = "acme.orders.v1.Orders/Create#ostrel.op.";
const WATCH: &str = "acme.orders.v1.Orders/Watch#ostrel.op.";

fn at_create(rule: SemanticRule, field: &str, message: &str) -> Described {
    violation(rule, &format!("{CREATE}{field}"), message)
}

fn at_watch(rule: SemanticRule, field: &str, message: &str) -> Described {
    violation(rule, &format!("{WATCH}{field}"), message)
}

struct RuleCase {
    rule: SemanticRule,
    passing: String,
    violating: String,
    errors: Vec<Described>,
    warnings: Vec<Described>,
    /// Whether the cluster of this case has no payload encryption provider.
    without_provider: bool,
}

fn error_case(
    rule: SemanticRule,
    passing: String,
    violating: String,
    errors: Vec<Described>,
) -> RuleCase {
    RuleCase {
        rule,
        passing,
        violating,
        errors,
        warnings: Vec::new(),
        without_provider: false,
    }
}

fn warning_case(
    rule: SemanticRule,
    passing: String,
    violating: String,
    warning: Described,
) -> RuleCase {
    RuleCase {
        rule,
        passing,
        violating,
        errors: Vec::new(),
        warnings: vec![warning],
        without_provider: false,
    }
}

/// A warning that is raised only where the cluster has no payload encryption provider.
fn unencrypted_case(
    rule: SemanticRule,
    passing: String,
    violating: String,
    warning: Described,
) -> RuleCase {
    RuleCase {
        without_provider: true,
        ..warning_case(rule, passing, violating, warning)
    }
}

const ALO_IN_A_STREAM: &str = "`AT_LEAST_ONCE` delivery requires the `REQUEST_RESPONSE` exchange pattern, not `REQUEST_STREAM`";
const STREAM_NEEDS_AMO: &str =
    "the `REQUEST_STREAM` exchange pattern requires `AT_MOST_ONCE` delivery, not `AT_LEAST_ONCE`";
const IDEMPOTENT_STREAM: &str =
    "idempotency requires the `REQUEST_RESPONSE` exchange pattern, not `REQUEST_STREAM`";
const ALO_WITHOUT_KEY: &str =
    "`AT_LEAST_ONCE` delivery requires `idempotency.source`: `key_field` or `key_header`";

#[expect(
    clippy::too_many_lines,
    reason = "one passing and one violating contract per rule code, side by side"
)]
fn rule_cases() -> Vec<RuleCase> {
    use SemanticRule as R;
    vec![
        error_case(
            R::AloRequiresUnary,
            unary("delivery: AT_LEAST_ONCE idempotency: { key_header: true }"),
            streaming("delivery: AT_LEAST_ONCE idempotency: { key_header: true }"),
            vec![
                at_watch(R::AloRequiresUnary, "delivery", ALO_IN_A_STREAM),
                at_watch(
                    R::IdempotencyRequiresUnary,
                    "idempotency.source",
                    IDEMPOTENT_STREAM,
                ),
                at_watch(R::StreamAlo, "delivery", STREAM_NEEDS_AMO),
            ],
        ),
        error_case(
            R::AloRequiresIdempotency,
            unary("delivery: AT_LEAST_ONCE idempotency: { key_field: \"order_id\" }"),
            unary("delivery: AT_LEAST_ONCE"),
            vec![at_create(
                R::AloRequiresIdempotency,
                "idempotency.source",
                ALO_WITHOUT_KEY,
            )],
        ),
        error_case(
            R::IdempotencyRequiresUnary,
            unary("idempotency: { key_header: true }"),
            streaming("idempotency: { key_header: true }"),
            vec![at_watch(
                R::IdempotencyRequiresUnary,
                "idempotency.source",
                IDEMPOTENT_STREAM,
            )],
        ),
        error_case(
            R::IdempotencyField,
            unary("idempotency: { key_field: \"order_id\" }"),
            unary("idempotency: { key_field: \"missing\" }"),
            vec![at_create(
                R::IdempotencyField,
                "idempotency.key_field",
                "key field `missing`: `acme.orders.v1.Req` has no field `missing`",
            )],
        ),
        error_case(
            R::DedupWindowLtTimeout,
            unary("timeout: \"1m\" idempotency: { key_header: true window: \"1m\" }"),
            unary("timeout: \"1m\" idempotency: { key_header: true window: \"30s\" }"),
            vec![at_create(
                R::DedupWindowLtTimeout,
                "idempotency.window",
                "`idempotency.window` 30s is shorter than `timeout` 1m",
            )],
        ),
        error_case(
            R::BroadcastRequiresUnary,
            unary("dispatch: BROADCAST"),
            streaming("dispatch: BROADCAST"),
            vec![at_watch(
                R::BroadcastRequiresUnary,
                "dispatch",
                "`BROADCAST` dispatch requires the `REQUEST_RESPONSE` exchange pattern, not `REQUEST_STREAM`",
            )],
        ),
        error_case(
            R::GroupSelectionUnicastOnly,
            unary("dispatch: UNICAST group_selection: { mode: TARGETED }"),
            unary("dispatch: BROADCAST group_selection: { mode: TARGETED }"),
            vec![at_create(
                R::GroupSelectionUnicastOnly,
                "group_selection.mode",
                "group selection mode `TARGETED` requires `UNICAST` dispatch, not `BROADCAST`",
            )],
        ),
        error_case(
            R::PreferredNeedsGroups,
            unary("group_selection: { mode: PREFERRED preferred: [\"eu\"] }"),
            unary("group_selection: { mode: PREFERRED }"),
            vec![at_create(
                R::PreferredNeedsGroups,
                "group_selection.preferred",
                "group selection mode `PREFERRED` requires at least one group in `group_selection.preferred`",
            )],
        ),
        error_case(
            R::TargetOnlyTargeted,
            unary("group_selection: { mode: TARGETED target: \"tenant\" }"),
            unary("group_selection: { target: \"tenant\" }"),
            vec![at_create(
                R::TargetOnlyTargeted,
                "group_selection.target",
                "`group_selection.target` requires group selection mode `TARGETED`, not `ANY`",
            )],
        ),
        error_case(
            R::InstancePreferenceUnicastOnly,
            unary(
                "dispatch: UNICAST group_selection: { prefer_instance_labels: { key: \"zone\" value: \"b\" } }",
            ),
            unary(
                "dispatch: BROADCAST group_selection: { prefer_instance_labels: { key: \"zone\" value: \"b\" } }",
            ),
            vec![at_create(
                R::InstancePreferenceUnicastOnly,
                "group_selection.prefer_instance_labels",
                "an instance preference the op sets requires `UNICAST` dispatch, not `BROADCAST`",
            )],
        ),
        error_case(
            R::InstancePreferenceWait,
            unary(
                "group_selection: { prefer_instance_labels: { key: \"zone\" value: \"b\" } prefer_instance_wait: \"5s\" }",
            ),
            unary(
                "group_selection: { prefer_instance_labels: { key: \"zone\" value: \"b\" } prefer_instance_wait: \"0s\" }",
            ),
            vec![at_create(
                R::InstancePreferenceWait,
                "group_selection.prefer_instance_wait",
                "the wait of an instance preference must be above zero and at most 1m, not 0s",
            )],
        ),
        error_case(
            R::CollectBroadcastOnly,
            unary("dispatch: BROADCAST collect: { policy: FIRST_OK }"),
            unary("collect: { policy: FIRST_OK }"),
            vec![at_create(
                R::CollectBroadcastOnly,
                "collect.policy",
                "collect policy `FIRST_OK` requires `BROADCAST` dispatch, not `UNICAST`",
            )],
        ),
        error_case(
            R::QuorumValue,
            unary("dispatch: BROADCAST collect: { policy: QUORUM quorum: 2 }"),
            unary("dispatch: BROADCAST collect: { policy: QUORUM }"),
            vec![at_create(
                R::QuorumValue,
                "collect.quorum",
                "collect policy `QUORUM` requires `collect.quorum` of at least 1, but it is unset",
            )],
        ),
        error_case(
            R::RetrySafety,
            unary("retry: { max_attempts: 3 retry_on: [NO_RESPONDERS] }"),
            unary("retry: { max_attempts: 3 retry_on: [RESPONDER_LOST] }"),
            vec![at_create(
                R::RetrySafety,
                "retry.retry_on",
                "`AT_MOST_ONCE` delivery cannot retry on `RESPONDER_LOST`; it may retry only on `NO_RESPONDERS`, `THROTTLED`, `OVERLOADED`, `APP_ERROR_RETRYABLE`, `UNAVAILABLE`",
            )],
        ),
        error_case(
            R::RetryStreams,
            streaming("retry: { max_attempts: 1 }"),
            streaming("retry: { max_attempts: 2 }"),
            vec![at_watch(
                R::RetryStreams,
                "retry.max_attempts",
                "the `REQUEST_STREAM` exchange pattern allows only 1 for `retry.max_attempts`, not 2",
            )],
        ),
        error_case(
            R::RetryValues,
            unary("retry: { max_attempts: 1 }"),
            unary("retry: { max_attempts: 0 }"),
            vec![at_create(
                R::RetryValues,
                "retry.max_attempts",
                "`retry.max_attempts` must be at least 1, not 0",
            )],
        ),
        error_case(
            R::AttemptTimeout,
            unary("timeout: \"10s\" attempt_timeout: \"10s\""),
            unary("timeout: \"10s\" attempt_timeout: \"11s\""),
            vec![at_create(
                R::AttemptTimeout,
                "attempt_timeout",
                "`attempt_timeout` 11s is longer than `timeout` 10s",
            )],
        ),
        error_case(
            R::WaitLtTimeout,
            unary("timeout: \"10s\" wait_for_responder: \"9s\""),
            unary("timeout: \"10s\" wait_for_responder: \"10s\""),
            vec![at_create(
                R::WaitLtTimeout,
                "wait_for_responder",
                "`wait_for_responder` 10s is not shorter than `timeout` 10s",
            )],
        ),
        error_case(
            R::ProgressInterval,
            unary("progress_interval: \"5s\""),
            unary("progress_interval: \"1s\""),
            vec![at_create(
                R::ProgressInterval,
                "progress_interval",
                "`progress_interval` 1s is shorter than the minimum 5s",
            )],
        ),
        error_case(
            R::ScopeIdentityOnly,
            unary("idempotency: { key_header: true scope: \"tenant\" }"),
            unary("idempotency: { key_header: true scope: \"request.order_id\" }"),
            vec![at_create(
                R::ScopeIdentityOnly,
                "idempotency.scope",
                "`idempotency.scope` references `request`; a scope may reference only `client`, `user`, `tenant` and `op`",
            )],
        ),
        warning_case(
            R::StreamOptionsStreamingOnly,
            streaming("stream: { window_items: 8 }"),
            unary("stream: { window_items: 8 }"),
            at_create(
                R::StreamOptionsStreamingOnly,
                "stream",
                "`stream` options are ignored on a `REQUEST_RESPONSE` op",
            ),
        ),
        error_case(
            R::StreamAlo,
            streaming("delivery: AT_MOST_ONCE"),
            streaming("delivery: AT_LEAST_ONCE"),
            vec![
                at_watch(R::AloRequiresUnary, "delivery", ALO_IN_A_STREAM),
                at_watch(
                    R::AloRequiresIdempotency,
                    "idempotency.source",
                    ALO_WITHOUT_KEY,
                ),
                at_watch(R::StreamAlo, "delivery", STREAM_NEEDS_AMO),
            ],
        ),
        error_case(
            R::StreamWindowItems,
            streaming("stream: { window_items: 1 }"),
            streaming("stream: { window_items: 0 }"),
            vec![at_watch(
                R::StreamWindowItems,
                "stream.window_items",
                "the `REQUEST_STREAM` exchange pattern needs `stream.window_items` of at least 1, not 0",
            )],
        ),
        error_case(
            R::StreamWindowBytes,
            streaming("stream: { window_bytes: 1024 max_item_bytes: 1024 }"),
            streaming("stream: { window_bytes: 1023 max_item_bytes: 1024 }"),
            vec![at_watch(
                R::StreamWindowBytes,
                "stream.window_bytes",
                "the `REQUEST_STREAM` exchange pattern needs `stream.window_bytes` of at least `stream.max_item_bytes`, 1024 bytes, not 1023",
            )],
        ),
        error_case(
            R::ErrorsResolve,
            unary("errors: [\"Failure\"]"),
            unary("errors: [\"Missing\"]"),
            vec![at_create(
                R::ErrorsResolve,
                "errors",
                "`Missing` does not resolve to a message type",
            )],
        ),
        error_case(
            R::QuotaDefinition,
            unary(
                "quotas: [{ name: \"q\" kind: RATE key: \"tenant\" rate_per_second: 1 burst: 1 }]",
            ),
            unary(
                "quotas: [{ name: \"q\" kind: RATE key: \"tenant\" rate_per_second: 0 burst: 1 }]",
            ),
            vec![at_create(
                R::QuotaDefinition,
                "quotas",
                "quota `q`: `RATE` requires a finite `rate_per_second` greater than 0, not 0",
            )],
        ),
        warning_case(
            R::RedeliveriesAloOnly,
            unary("delivery: AT_LEAST_ONCE idempotency: { key_header: true } max_redeliveries: 5"),
            unary("max_redeliveries: 5"),
            at_create(
                R::RedeliveriesAloOnly,
                "max_redeliveries",
                "`max_redeliveries` is ignored with `AT_MOST_ONCE` delivery",
            ),
        ),
        warning_case(
            R::TokenForward,
            unary("forward_token: true expose: [\"internal\"]"),
            unary("forward_token: true expose: [\"public\"]"),
            at_create(
                R::TokenForward,
                "forward_token",
                "`forward_token` has no user token to forward from listener `public`, which serves label `public` with `accept_user_auth: false`",
            ),
        ),
        unencrypted_case(
            R::ForwardTokenUnencrypted,
            unary("expose: [\"internal\"]"),
            unary("forward_token: true expose: [\"internal\"]"),
            at_create(
                R::ForwardTokenUnencrypted,
                "forward_token",
                "`forward_token` keeps the user token of each call unencrypted in the Backend until the call ends, because the cluster has no `crypto.payload_encryption` provider",
            ),
        ),
        warning_case(
            R::QuotaKeyAnonymous,
            unary(
                "quotas: [{ name: \"q\" kind: RATE key: \"tenant\" rate_per_second: 1 burst: 1 }]",
            ),
            unary(
                "expose: [\"open\"] quotas: [{ name: \"q\" kind: RATE key: \"tenant\" rate_per_second: 1 burst: 1 }]",
            ),
            at_create(
                R::QuotaKeyAnonymous,
                "quotas",
                "quota `q` is keyed by who calls: its key is empty for a caller that no client identified and whose user token gives no attribute the key reads, so the quota is left out of that caller's calls; listener `open` serves label `open` with `require_client_auth: false`",
            ),
        ),
        warning_case(
            R::QuotaNameCluster,
            unary(
                "quotas: [{ name: \"q\" kind: RATE key: \"tenant\" rate_per_second: 1 burst: 1 }]",
            ),
            unary(
                "quotas: [{ name: \"clash\" kind: RATE key: \"tenant\" rate_per_second: 1 burst: 1 }]",
            ),
            at_create(
                R::QuotaNameCluster,
                "quotas",
                "quota `clash` has the name of cluster quota `clash`, whose op glob `acme.*` covers this op, so every call to the op ends `REJECTED/POLICY_INVALID`",
            ),
        ),
        RuleCase {
            without_provider: true,
            ..error_case(
                R::EncryptionWithoutProvider,
                unary("encrypt_payloads: false"),
                unary("encrypt_payloads: true"),
                vec![at_create(
                    R::EncryptionWithoutProvider,
                    "encrypt_payloads",
                    "`encrypt_payloads` asks for the payloads of each call to be encrypted, but the cluster has no `crypto.payload_encryption` provider, so the op is invalid and every call to it ends `REJECTED/POLICY_INVALID`",
                )],
            )
        },
        error_case(
            R::OpNamesTooLong,
            unary(""),
            contract(&format!(
                "rpc Create{0}(Req) returns (Res);",
                "x".repeat(2048)
            )),
            vec![violation(
                R::OpNamesTooLong,
                &format!("acme.orders.v1.Orders/Create{}", "x".repeat(2048)),
                "the names of the op, its request, its response and its declared errors total 2112 bytes, over the 2048 a frame may carry beside a payload",
            )],
        ),
    ]
}

#[test]
fn rule_cases_cover_every_rule_once_in_order() {
    let rules: Vec<SemanticRule> = rule_cases().iter().map(|case| case.rule).collect();

    assert_eq!(rules, SemanticRule::ALL);
}

#[test]
fn every_rule_accepts_its_passing_contract_without_warnings() {
    for case in rule_cases() {
        assert_eq!(
            outcome_for(&case.passing, !case.without_provider),
            (Vec::new(), Vec::new()),
            "{}",
            case.rule
        );
    }
}

#[test]
fn every_rule_reports_its_violating_contract_with_its_code_path_and_severity() {
    for case in rule_cases() {
        assert_eq!(
            outcome_for(&case.violating, !case.without_provider),
            (case.errors, case.warnings),
            "{}",
            case.rule
        );
    }
}

#[test]
fn contract_without_ops_passes() {
    let cel = cel_compiler();
    let listeners = listeners();

    assert_eq!(
        SemanticRules::new(&cel, &listeners, &[]).check(&[]),
        Ok(Vec::new())
    );
}

#[test]
fn contract_with_only_warnings_is_accepted_with_them() {
    let warnings = check(&unary("max_redeliveries: 5 stream: { window_items: 8 }"))
        .expect("warnings do not reject a contract");

    assert_eq!(
        owned(&warnings),
        [
            at_create(
                SemanticRule::StreamOptionsStreamingOnly,
                "stream",
                "`stream` options are ignored on a `REQUEST_RESPONSE` op",
            ),
            at_create(
                SemanticRule::RedeliveriesAloOnly,
                "max_redeliveries",
                "`max_redeliveries` is ignored with `AT_MOST_ONCE` delivery",
            ),
        ]
    );
}

#[test]
fn every_violation_of_every_op_is_reported_together_in_op_then_rule_order() {
    let body = contract(
        "rpc Create(Req) returns (Res) { option (ostrel.op) = { retry: { max_attempts: 0 } max_redeliveries: 5 delivery: AT_LEAST_ONCE }; }\n\
         rpc Watch(Req) returns (stream Res) { option (ostrel.op) = { dispatch: BROADCAST forward_token: true expose: [\"public\"] }; }",
    );

    let errors = check(&body).expect_err("the contract breaks rules");

    assert_eq!(
        owned(errors.errors()),
        [
            at_create(
                SemanticRule::AloRequiresIdempotency,
                "idempotency.source",
                ALO_WITHOUT_KEY
            ),
            at_create(
                SemanticRule::RetryValues,
                "retry.max_attempts",
                "`retry.max_attempts` must be at least 1, not 0",
            ),
            at_watch(
                SemanticRule::BroadcastRequiresUnary,
                "dispatch",
                "`BROADCAST` dispatch requires the `REQUEST_RESPONSE` exchange pattern, not `REQUEST_STREAM`",
            ),
        ]
    );
    assert_eq!(
        owned(errors.warnings()),
        [at_watch(
            SemanticRule::TokenForward,
            "forward_token",
            "`forward_token` has no user token to forward from listener `public`, which serves label `public` with `accept_user_auth: false`",
        )]
    );
}

#[test]
fn errors_display_every_error_but_not_the_warnings() {
    let errors = check(&unary(
        "retry: { max_attempts: 0 } progress_interval: \"1s\" max_redeliveries: 5",
    ))
    .expect_err("the contract breaks rules");

    assert_eq!(
        errors.to_string(),
        "contract breaks semantic rules: \
         acme.orders.v1.Orders/Create#ostrel.op.retry.max_attempts: RETRY_VALUES: `retry.max_attempts` must be at least 1, not 0; \
         acme.orders.v1.Orders/Create#ostrel.op.progress_interval: PROGRESS_INTERVAL: `progress_interval` 1s is shorter than the minimum 5s"
    );
}

#[test]
fn value_from_service_defaults_is_reported_at_the_service() {
    let body = contract(
        "option (ostrel.service_defaults) = { delivery: AT_LEAST_ONCE idempotency: { key_header: true } };\n\
         rpc Create(Req) returns (Res);\n\
         rpc Watch(Req) returns (stream Res) { option (ostrel.op) = { delivery: AT_MOST_ONCE }; }\n\
         rpc Upload(stream Req) returns (Res);",
    );

    let errors = check(&body).expect_err("Upload inherits AT_LEAST_ONCE");

    assert_eq!(
        owned(errors.errors()),
        [
            violation(
                SemanticRule::IdempotencyRequiresUnary,
                "acme.orders.v1.Orders#ostrel.service_defaults.idempotency.source",
                IDEMPOTENT_STREAM,
            ),
            violation(
                SemanticRule::AloRequiresUnary,
                "acme.orders.v1.Orders#ostrel.service_defaults.delivery",
                "`AT_LEAST_ONCE` delivery requires the `REQUEST_RESPONSE` exchange pattern, not `STREAM_REQUEST`",
            ),
            violation(
                SemanticRule::IdempotencyRequiresUnary,
                "acme.orders.v1.Orders#ostrel.service_defaults.idempotency.source",
                "idempotency requires the `REQUEST_RESPONSE` exchange pattern, not `STREAM_REQUEST`",
            ),
            violation(
                SemanticRule::StreamAlo,
                "acme.orders.v1.Orders#ostrel.service_defaults.delivery",
                "the `STREAM_REQUEST` exchange pattern requires `AT_MOST_ONCE` delivery, not `AT_LEAST_ONCE`",
            ),
        ]
    );
}
