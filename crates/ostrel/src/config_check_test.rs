use std::ffi::OsString;
use std::io;

use ostrel_config::{ConfigDuration, SecretSource};
use ostrel_registry::op_policy::{
    Cap, CapViolation, ClusterPolicyProblem, ExceedingValue, LimitValue, PolicyField, SourceLayer,
};

use super::*;

const LISTENER_ONLY: &str = "\
cluster:
  name: test-cluster
backend:
  kind: memory
listeners:
  - name: internal
    kind: grpc
    bind: 127.0.0.1:7700
    require_client_auth: false
";

const MINIMAL: &str = "\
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
";

fn config_of(yaml: &str) -> ClusterConfig {
    ClusterConfig::from_yaml(yaml).expect("the fixture's config parses")
}

fn nothing() -> SecretSource<'static> {
    SecretSource {
        env_var: &|_| None,
        read_file: &|_| Err(io::Error::from(io::ErrorKind::NotFound)),
    }
}

fn problems(yaml: &str) -> Vec<String> {
    match CheckedConfig::of(config_of(yaml), Secrets::Resolve, &nothing()) {
        Ok(_checked) => Vec::new(),
        Err(problems) => problems
            .problems()
            .iter()
            .map(ToString::to_string)
            .collect(),
    }
}

#[test]
fn a_config_that_holds_builds_what_the_node_derives_from_it() {
    let checked = CheckedConfig::of(config_of(MINIMAL), Secrets::Resolve, &nothing())
        .expect("the minimal config holds");

    assert_eq!(checked.config.cluster.name, "test-cluster");
    assert_eq!(
        checked.policy.caps().max_timeout,
        ConfigDuration::from_hours(4),
        "the built-in caps are in the cluster policy"
    );
}

#[test]
fn a_listener_that_requires_client_auth_without_the_auth_client_section_is_a_problem_with_its_path()
{
    let without_section = MINIMAL.replace("    require_client_auth: false\n", "");
    assert_eq!(
        problems(&without_section),
        [
            "`listeners[0].require_client_auth`: needs the `auth.client` section, which the config does not have"
        ]
    );
}

#[test]
fn every_structural_violation_is_one_problem_of_its_own() {
    assert_eq!(
        problems(
            "\
cluster:
  name: \"\"
backend:
  kind: memory
listeners: []
"
        ),
        vec![
            "`cluster.name`: must not be empty".to_owned(),
            "`listeners`: must not be empty".to_owned(),
        ]
    );
}

#[test]
fn a_cluster_default_above_a_cap_is_a_problem_of_the_cluster_policy() {
    let problems = CheckedConfig::of(
        config_of(&format!(
            "{MINIMAL}\
caps:
  max_timeout: 1s
defaults:
  op_policy:
    timeout: 1h
"
        )),
        Secrets::Resolve,
        &nothing(),
    )
    .err()
    .expect("the default exceeds the cap");

    assert_eq!(
        problems.problems(),
        [
            ConfigProblem::Policy(ClusterPolicyProblem::CapExceeded(CapViolation {
                field: PolicyField::Timeout,
                group: None,
                value: ExceedingValue::Set(LimitValue::Duration(ConfigDuration::from_hours(1))),
                cap: Cap::MaxTimeout,
                cap_value: LimitValue::Duration(ConfigDuration::from_secs(1)),
                source: SourceLayer::Cluster,
            })),
            ConfigProblem::Policy(ClusterPolicyProblem::CapExceeded(CapViolation {
                field: PolicyField::AttemptTimeout,
                group: None,
                value: ExceedingValue::UnsetBoundedBy {
                    field: PolicyField::Timeout,
                    bound: LimitValue::Duration(ConfigDuration::from_hours(1)),
                },
                cap: Cap::MaxAttemptTimeout,
                cap_value: LimitValue::Duration(ConfigDuration::from_secs(1)),
                source: SourceLayer::Cluster,
            })),
        ],
        "an attempt cannot outlive its call, so the unset attempt timeout is over its cap too"
    );
}

#[test]
fn an_expression_of_every_section_is_compiled_against_its_own_environment() {
    assert_eq!(
        problems(&format!(
            "{LISTENER_ONLY}\
tenancy:
  tenant: nonsense
registry:
  ownership:
    - prefix: acme.
      allow: nonsense
quotas:
  - name: per-tenant
    ops: [\"acme.*\"]
    kind: rate
    key: nonsense
    rate_per_second: 10
    burst: 20
auth:
  user:
    issuers:
      - name: corp
        issuer: https://idp.acme.com
        audiences: [ostrel-api]
  authz:
    default_call: nonsense
  control:
    roles:
      admin: nonsense
control:
  ui:
    enabled: false
"
        )),
        vec![
            "auth.authz.default_call: unknown variable `nonsense`".to_owned(),
            "tenancy.tenant: unknown variable `nonsense`".to_owned(),
            "auth.control.roles.admin does not compile: unknown variable `nonsense`".to_owned(),
            "registry.ownership[0].allow does not compile: unknown variable `nonsense`".to_owned(),
            "quotas[0].key: unknown variable `nonsense`".to_owned(),
        ]
    );
}

const CONTROL_AUTH_ONLY: &str = "  control:\n    issuers:\n      - name: login\n        issuer: https://login.acme.com\n        audiences: [ostrel-control]\n";

#[test]
fn a_node_that_asks_a_token_of_its_control_port_and_says_nothing_of_the_ui_is_refused_for_each_key_naming_the_way_out()
 {
    let way_out = "required when `control.ui.enabled` is true, which is its default: set it to false to serve no UI";

    assert_eq!(
        problems(&format!("{MINIMAL}{CONTROL_AUTH_ONLY}")),
        [
            format!("`control.public_url`: {way_out}"),
            format!("`control.session.cookie_key`: {way_out}"),
            format!("`auth.control.ui`: {way_out}"),
        ]
    );
}

const MCP_WARNING: &str = "control.public_url: MCP_RESOURCE_UNNAMED: `control.mcp.enabled` is true and `control.public_url` is not set, so the protected resource metadata of the MCP endpoint names the address the control port bound, which is not the one clients reach it at behind a proxy or a load balancer";

fn without_a_ui() -> String {
    format!("{MINIMAL}{CONTROL_AUTH_ONLY}control:\n  ui:\n    enabled: false\n")
}

#[test]
fn mcp_served_by_a_node_that_names_no_public_url_is_a_warning_naming_the_key() {
    assert_eq!(warnings(&without_a_ui()), [MCP_WARNING]);
}

#[test]
fn a_public_url_or_mcp_turned_off_or_no_control_port_leaves_the_warning_out() {
    let named = format!("{}  public_url: https://ostrel.acme.com\n", without_a_ui());
    let off = format!("{}  mcp:\n    enabled: false\n", without_a_ui());

    assert_eq!(warnings(&named), Vec::<String>::new());
    assert_eq!(warnings(&off), Vec::<String>::new());
    assert_eq!(warnings(MINIMAL), Vec::<String>::new());
}

#[test]
fn the_same_node_with_the_ui_turned_off_is_not_refused() {
    assert_eq!(
        problems(&format!(
            "{MINIMAL}{CONTROL_AUTH_ONLY}control:\n  ui:\n    enabled: false\n"
        )),
        Vec::<String>::new()
    );
}

#[test]
fn a_cluster_quota_no_limiter_can_hold_is_a_problem_of_its_own() {
    assert_eq!(
        problems(&format!(
            "{MINIMAL}\
quotas:
  - name: too-fine
    ops: [\"acme.*\"]
    kind: rate
    key: tenant
    rate_per_second: 2000000
    burst: 1
  - name: too-long
    ops: [\"acme.*\"]
    kind: rate
    key: tenant
    rate_per_second: 0.00001
    burst: 10000
  - name: fine
    ops: [\"acme.*\"]
    kind: rate
    key: tenant
    rate_per_second: 1000000
    burst: 1
"
        )),
        vec![
            "quotas[0]: quota `too-fine` is a rate quota above one call per microsecond".to_owned(),
            "quotas[1]: quota `too-long` is a rate quota whose burst spans more than a year at its rate"
                .to_owned(),
        ]
    );
}

#[test]
fn the_cluster_defaults_own_expressions_are_compiled_too() {
    assert_eq!(
        problems(&format!(
            "{MINIMAL}\
defaults:
  op_policy:
    idempotency:
      scope: nonsense
    group_selection:
      mode: TARGETED
      target: nonsense
"
        )),
        vec![
            "defaults.op_policy.idempotency.scope: unknown variable `nonsense`".to_owned(),
            "defaults.op_policy.group_selection.target: unknown variable `nonsense`".to_owned(),
        ]
    );
}

#[test]
fn a_user_token_issuers_attribute_mapping_is_compiled() {
    assert_eq!(
        problems(&format!(
            "{LISTENER_ONLY}\
auth:
  user:
    issuers:
      - name: corporate
        issuer: https://login.acme.com
        audiences: [ostrel]
        attributes:
          team: nonsense
"
        )),
        vec![
            "attribute `team` of token issuer `corporate` does not compile: unknown variable `nonsense`"
                .to_owned()
        ]
    );
}

#[test]
fn a_federation_entrys_expressions_are_compiled() {
    assert_eq!(
        problems(&format!(
            "{LISTENER_ONLY}\
auth:
  user:
    issuers:
      - name: corp
        issuer: https://idp.acme.com
        audiences: [ostrel-api]
  client:
    issuer: https://ostrel.internal.acme.com
    signing_keys_env: OSTREL_SIGNING_KEYS
    federation:
      - name: ci
        issuer: https://token.actions.githubusercontent.com
        audience: ostrel
        client_id: nonsense
"
        )),
        vec![
            "auth.client.signing_keys: environment variable `OSTREL_SIGNING_KEYS` is not set"
                .to_owned(),
            "the client_id expression of federation entry `ci` does not compile: unknown variable `nonsense`"
                .to_owned(),
        ]
    );
}

#[test]
fn skipping_the_secrets_leaves_their_references_unread() {
    let yaml = format!(
        "{LISTENER_ONLY}\
auth:
  user:
    issuers:
      - name: corp
        issuer: https://idp.acme.com
        audiences: [ostrel-api]
  client:
    issuer: https://ostrel.internal.acme.com
    signing_keys_env: OSTREL_SIGNING_KEYS
"
    );

    let resolved = CheckedConfig::of(config_of(&yaml), Secrets::Resolve, &nothing());
    let skipped = CheckedConfig::of(config_of(&yaml), Secrets::Skip, &nothing());

    assert_eq!(
        resolved
            .err()
            .map(|problems| problems.to_string())
            .as_deref(),
        Some("auth.client.signing_keys: environment variable `OSTREL_SIGNING_KEYS` is not set")
    );
    assert!(skipped.is_ok(), "nothing else is wrong with it");
}

#[test]
fn a_limit_on_every_expression_that_cannot_hold_is_a_problem_of_its_own() {
    assert_eq!(
        problems(&format!(
            "{LISTENER_ONLY}\
auth:
  user:
    issuers:
      - name: corp
        issuer: https://idp.acme.com
        audiences: [ostrel-api]
  cel:
    max_cost: 0
"
        )),
        vec!["auth.cel.max_cost must be at least 1".to_owned()]
    );
}

#[test]
fn the_problems_of_one_config_read_one_per_line() {
    let reported = CheckedConfig::of(
        config_of(
            "\
cluster:
  name: \"\"
backend:
  kind: memory
listeners: []
",
        ),
        Secrets::Resolve,
        &nothing(),
    )
    .err()
    .expect("the config is broken");

    assert_eq!(
        reported.to_string(),
        "`cluster.name`: must not be empty\n`listeners`: must not be empty"
    );
}

#[tokio::test]
async fn reaching_a_backend_that_answers_adds_no_problem() {
    let checked = CheckedConfig::of(config_of(MINIMAL), Secrets::Resolve, &nothing())
        .expect("the minimal config holds");

    assert!(
        reach_backend(&checked.config, &nothing()).await.is_ok(),
        "the in-memory backend answers"
    );
}

#[tokio::test]
async fn a_backend_that_cannot_be_reached_is_one_problem() {
    let checked = CheckedConfig::of(
        config_of(
            "\
cluster:
  name: test-cluster
backend:
  kind: redis
  redis:
    url_env: OSTREL_REDIS_URL
    command_timeout: 100ms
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
",
        ),
        Secrets::Skip,
        &nothing(),
    )
    .expect("nothing but the secret is wrong with it");
    let (_held, address) = crate::test_support::refusing();
    let source = SecretSource {
        env_var: &|name| {
            (name == "OSTREL_REDIS_URL").then(|| OsString::from(format!("redis://{address}/")))
        },
        read_file: &|_| Err(io::Error::from(io::ErrorKind::NotFound)),
    };

    let problem = reach_backend(&checked.config, &source)
        .await
        .expect_err("nothing listens there");

    assert!(
        problem
            .to_string()
            .starts_with("the backend cannot be reached: cannot connect to Redis: "),
        "{problem}"
    );
}

const OPEN_LISTENERS: &str = "\
cluster:
  name: test-cluster
backend:
  kind: memory
listeners:
  - name: internal
    kind: grpc
    bind: 127.0.0.1:7700
    expose: [internal]
  - name: edge-a
    kind: http
    bind: 127.0.0.1:7701
    expose: [public]
    require_client_auth: false
  - name: edge-b
    kind: http
    bind: 127.0.0.1:7702
    expose: [public]
    require_client_auth: false
auth:
  user:
    issuers:
      - name: corp
        issuer: https://idp.acme.com
        audiences: [ostrel-api]
  client:
    issuer: https://ostrel.internal.acme.com
    signing_keys_env: OSTREL_SIGNING_KEYS
";

fn quota(name: &str, key: &str) -> String {
    format!(
        "  - name: {name}\n    ops: [\"acme.*\"]\n    kind: rate\n    key: \"{key}\"\n    rate_per_second: 1\n    burst: 1\n"
    )
}

fn warnings(yaml: &str) -> Vec<String> {
    CheckedConfig::of(config_of(yaml), Secrets::Skip, &nothing())
        .expect("the config holds")
        .warnings
        .iter()
        .map(ToString::to_string)
        .collect()
}

fn said(clause: &str, index: usize, quota: &str, listener: &str) -> String {
    format!(
        "quotas[{index}].key: QUOTA_KEY_ANONYMOUS: quota `{quota}` {clause}; listener `{listener}` has `require_client_auth: false`"
    )
}

const LEFT_OUT: &str = "is keyed by who calls: its key is empty for a caller that no client identified and whose user token gives no attribute the key reads, so the quota is left out of that caller's calls";
const REJECTED: &str = "is keyed by who calls: its key cannot be computed for a caller that no client identified and whose user token gives no attribute the key reads, so every call of that caller is rejected with `QUOTA_KEY_UNRESOLVED`";
const UNDETERMINED: &str = "is keyed by who calls and by the call: for a caller that no client identified and whose user token gives no attribute the key reads, its key may be empty, so the quota is left out of the call, or may not be computable, so the call is rejected with `QUOTA_KEY_UNRESOLVED`, and which it is depends on the call";

fn anonymous(index: usize, quota: &str, listener: &str) -> String {
    said(LEFT_OUT, index, quota, listener)
}

#[test]
fn a_cluster_quota_keyed_by_who_calls_beside_a_listener_that_needs_no_client_auth_is_a_warning_for_each_listener()
 {
    let yaml = format!(
        "{OPEN_LISTENERS}quotas:\n{}",
        quota("per-client", "client.id")
    );

    assert_eq!(
        warnings(&yaml),
        [
            anonymous(0, "per-client", "edge-a"),
            anonymous(0, "per-client", "edge-b")
        ]
    );
}

#[test]
fn the_warnings_are_in_the_order_of_the_quotas_then_the_listeners() {
    let yaml = format!(
        "{OPEN_LISTENERS}quotas:\n{}{}{}",
        quota("by-tenant", "tenant"),
        quota("constant", "'all'"),
        quota("by-user", "user.subject")
    );

    assert_eq!(
        warnings(&yaml),
        [
            anonymous(0, "by-tenant", "edge-a"),
            anonymous(0, "by-tenant", "edge-b"),
            said(REJECTED, 2, "by-user", "edge-a"),
            said(REJECTED, 2, "by-user", "edge-b"),
        ]
    );
}

#[test]
fn each_kind_of_key_that_reads_the_caller_says_what_happens_to_a_caller_nobody_identified() {
    for (key, clause) in [
        ("client.id", LEFT_OUT),
        ("tenant", LEFT_OUT),
        ("has(user.subject) ? user.subject : client.id", LEFT_OUT),
        ("user.subject", REJECTED),
        ("client.labels.team", REJECTED),
        ("client.id + '/' + user.subject", REJECTED),
        ("client.id + string(now)", UNDETERMINED),
    ] {
        let yaml = format!("{OPEN_LISTENERS}quotas:\n{}", quota("q", key));

        assert_eq!(
            warnings(&yaml),
            [
                said(clause, 0, "q", "edge-a"),
                said(clause, 0, "q", "edge-b")
            ],
            "key `{key}`"
        );
    }
}

#[test]
fn a_key_that_computes_to_something_for_a_caller_nobody_identified_is_no_warning() {
    let yaml = format!(
        "{OPEN_LISTENERS}quotas:\n{}",
        quota("q", "has(user.subject) ? user.subject : 'anonymous'")
    );

    assert_eq!(warnings(&yaml), Vec::<String>::new());
}

#[test]
fn a_key_that_reads_nothing_of_the_caller_is_no_warning() {
    let yaml = format!("{OPEN_LISTENERS}quotas:\n{}", quota("constant", "'all'"));

    assert_eq!(warnings(&yaml), Vec::<String>::new());
}

#[test]
fn a_config_whose_listeners_all_need_client_auth_is_no_warning() {
    let yaml = OPEN_LISTENERS.replace("    require_client_auth: false\n", "");
    let yaml = format!("{yaml}quotas:\n{}", quota("per-client", "client.id"));

    assert_eq!(warnings(&yaml), Vec::<String>::new());
}

#[test]
fn a_config_without_quotas_is_no_warning() {
    assert_eq!(warnings(OPEN_LISTENERS), Vec::<String>::new());
}

#[test]
fn a_cluster_quota_keyed_by_the_tenant_warns_of_nothing_where_the_config_gives_a_caller_nobody_identified_one()
 {
    let public = format!(
        "{OPEN_LISTENERS}tenancy:\n  tenant: \"'public'\"\nquotas:\n{}",
        quota("by-tenant", "tenant")
    );
    let default_tenancy = format!("{OPEN_LISTENERS}quotas:\n{}", quota("by-tenant", "tenant"));

    assert_eq!(warnings(&public), Vec::<String>::new());
    assert_eq!(
        warnings(&default_tenancy),
        [
            anonymous(0, "by-tenant", "edge-a"),
            anonymous(0, "by-tenant", "edge-b")
        ],
        "the same quota warns where the tenant of such a caller is empty"
    );
}

#[test]
fn a_cluster_quota_warns_of_nothing_where_the_tenant_of_a_caller_nobody_identified_cannot_be_resolved()
 {
    let unresolvable = format!(
        "{OPEN_LISTENERS}tenancy:\n  tenant: \"user.subject\"\nquotas:\n{}",
        quota("per-client", "client.id")
    );
    let resolvable = format!(
        "{OPEN_LISTENERS}quotas:\n{}",
        quota("per-client", "client.id")
    );

    assert_eq!(warnings(&unresolvable), Vec::<String>::new());
    assert_eq!(warnings(&resolvable).len(), 2);
}

#[test]
fn a_section_the_node_reads_is_no_warning_whatever_the_file_sets_in_it() {
    let yaml = format!("{OPEN_LISTENERS}control:\n  mcp:\n    allow_writes: true\n");

    assert_eq!(warnings(&yaml), Vec::<String>::new());
}

#[test]
fn a_file_that_sets_no_section_nothing_reads_warns_of_none() {
    assert_eq!(warnings(OPEN_LISTENERS), Vec::<String>::new());
}

#[test]
fn a_section_the_node_reads_adds_no_warning_to_those_of_the_quotas() {
    let yaml = format!(
        "{OPEN_LISTENERS}quotas:\n{}control:\n  mcp:\n    allow_writes: true\n",
        quota("per-client", "client.id")
    );

    assert_eq!(
        warnings(&yaml),
        [
            anonymous(0, "per-client", "edge-a"),
            anonymous(0, "per-client", "edge-b"),
        ]
    );
}

fn with_redis(heartbeat_interval: &str, command_timeout: &str) -> String {
    let redis = format!(
        "backend:\n  kind: redis\n  redis:\n    url_env: OSTREL_REDIS_URL\n    command_timeout: {command_timeout}\nresponders:\n  heartbeat_interval: {heartbeat_interval}\n"
    );
    OPEN_LISTENERS.replace("backend:\n  kind: memory\n", &redis)
}

fn the_interval_is_too_short(interval: &str, timeout: &str) -> String {
    format!(
        "responders.heartbeat_interval: HEARTBEAT_NOT_ABOVE_COMMAND_TIMEOUT: the interval {interval} is not greater than `backend.redis.command_timeout` {timeout}, so a Backend command that times out outlasts the interval and the heartbeat step of a Session is given up at its deadline"
    )
}

#[test]
fn a_heartbeat_interval_no_longer_than_the_redis_command_timeout_is_a_warning() {
    assert_eq!(
        warnings(&with_redis("1s", "5s")),
        [the_interval_is_too_short("1s", "5s")]
    );
}

#[test]
fn a_heartbeat_interval_equal_to_the_redis_command_timeout_is_a_warning() {
    assert_eq!(
        warnings(&with_redis("2s", "2s")),
        [the_interval_is_too_short("2s", "2s")]
    );
}

#[test]
fn a_heartbeat_interval_one_millisecond_above_the_redis_command_timeout_warns_of_nothing() {
    assert_eq!(warnings(&with_redis("2001ms", "2s")), Vec::<String>::new());
}

#[test]
fn the_default_heartbeat_interval_and_command_timeout_warn_of_nothing() {
    let defaults = with_redis("10s", "2s");

    assert_eq!(warnings(&defaults), Vec::<String>::new());
}

#[test]
fn a_cluster_on_the_memory_backend_has_no_command_timeout_to_compare_with_the_heartbeat_interval() {
    let yaml = format!("{OPEN_LISTENERS}responders:\n  heartbeat_interval: 1ms\n");

    assert_eq!(warnings(&yaml), Vec::<String>::new());
}

#[test]
fn the_heartbeat_warning_is_the_only_one_of_a_file_that_also_sets_a_section_the_node_reads() {
    let yaml = format!(
        "{}control:\n  mcp:\n    allow_writes: true\n",
        with_redis("1s", "5s")
    );

    assert_eq!(warnings(&yaml), [the_interval_is_too_short("1s", "5s")]);
}

fn with_postgres(heartbeat_interval: &str, command_timeout: &str) -> String {
    let postgres = format!(
        "backend:\n  kind: postgres\n  postgres:\n    url_env: OSTREL_POSTGRES_URL\n    command_timeout: {command_timeout}\nresponders:\n  heartbeat_interval: {heartbeat_interval}\n"
    );
    OPEN_LISTENERS.replace("backend:\n  kind: memory\n", &postgres)
}

const POSTGRES_INERT: &str =
    "backend.postgres: SECTION_INERT: this release accepts the section and does nothing with it";

fn the_interval_is_too_short_for_postgres(interval: &str, timeout: &str) -> String {
    format!(
        "responders.heartbeat_interval: HEARTBEAT_NOT_ABOVE_COMMAND_TIMEOUT: the interval {interval} is not greater than `backend.postgres.command_timeout` {timeout}, so a Backend command that times out outlasts the interval and the heartbeat step of a Session is given up at its deadline"
    )
}

#[test]
fn a_heartbeat_interval_no_longer_than_the_postgres_command_timeout_is_a_warning() {
    assert_eq!(
        warnings(&with_postgres("1s", "5s")),
        [
            the_interval_is_too_short_for_postgres("1s", "5s"),
            POSTGRES_INERT.to_owned()
        ]
    );
}

#[test]
fn a_heartbeat_interval_equal_to_the_postgres_command_timeout_is_a_warning() {
    assert_eq!(
        warnings(&with_postgres("2s", "2s")),
        [
            the_interval_is_too_short_for_postgres("2s", "2s"),
            POSTGRES_INERT.to_owned()
        ]
    );
}

#[test]
fn a_heartbeat_interval_one_millisecond_above_the_postgres_command_timeout_raises_no_heartbeat_warning()
 {
    assert_eq!(warnings(&with_postgres("2001ms", "2s")), [POSTGRES_INERT]);
}

#[test]
fn the_default_heartbeat_interval_and_postgres_command_timeout_raise_no_heartbeat_warning() {
    assert_eq!(warnings(&with_postgres("10s", "2s")), [POSTGRES_INERT]);
}

#[test]
fn the_redis_warning_still_names_the_redis_key() {
    assert_eq!(
        warnings(&with_redis("2s", "2s")),
        [the_interval_is_too_short("2s", "2s")]
    );
}

const POSTGRES_BACKEND: &str = "\
backend:
  kind: postgres
  postgres:
    url_env: OSTREL_POSTGRES_URL
    schema: ostrel_prod
    pool_size: 8
    command_timeout: 3s
    tls: { enabled: true, ca_file: /etc/ca.pem, client_cert: { cert_file: /etc/client.pem, key_file: /run/client.key } }
    notifications: { enabled: true, url_env: OSTREL_POSTGRES_LISTEN_URL, connections: 2 }
";

fn postgres_cluster() -> String {
    OPEN_LISTENERS.replace("backend:\n  kind: memory\n", POSTGRES_BACKEND)
}

#[test]
fn a_postgres_config_with_every_key_set_checks_clean_without_resolving_secrets() {
    let checked = CheckedConfig::of(config_of(&postgres_cluster()), Secrets::Skip, &nothing())
        .expect("a valid Postgres config holds");
    assert_eq!(
        checked
            .warnings
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        [POSTGRES_INERT]
    );
}

#[test]
fn a_postgres_config_resolves_its_url_and_its_listen_url_and_its_client_key() {
    let source = SecretSource {
        env_var: &|name| match name {
            "OSTREL_POSTGRES_URL" | "OSTREL_POSTGRES_LISTEN_URL" | "OSTREL_SIGNING_KEYS" => {
                Some(OsString::from("x"))
            }
            _ => None,
        },
        read_file: &|path| {
            if path == Path::new("/run/client.key") {
                Ok(b"key".to_vec())
            } else {
                Err(io::Error::from(io::ErrorKind::NotFound))
            }
        },
    };
    let resolved = CheckedConfig::of(config_of(&postgres_cluster()), Secrets::Resolve, &source);
    assert!(
        resolved.is_ok(),
        "every reference resolves: {:?}",
        resolved.err().map(|p| p.to_string())
    );
}

#[test]
fn an_unresolvable_postgres_url_is_named_by_its_key_and_skipped_with_no_secrets() {
    let yaml = postgres_cluster();
    let resolved = CheckedConfig::of(config_of(&yaml), Secrets::Resolve, &nothing());
    let skipped = CheckedConfig::of(config_of(&yaml), Secrets::Skip, &nothing());

    let message = resolved.err().map(|problems| problems.to_string());
    let message = message.expect("the references do not resolve");
    assert!(
        message.contains(
            "backend.postgres.url: environment variable `OSTREL_POSTGRES_URL` is not set"
        ),
        "{message}"
    );
    assert!(
        message.contains(
            "backend.postgres.notifications.url: environment variable `OSTREL_POSTGRES_LISTEN_URL` is not set"
        ),
        "{message}"
    );
    assert!(
        message.contains(
            "backend.postgres.tls.client_cert.key: cannot read secret file `/run/client.key`"
        ),
        "{message}"
    );
    assert!(skipped.is_ok(), "nothing else is wrong with it");
}

#[test]
fn a_listen_url_beside_disabled_notifications_is_a_problem_of_the_config() {
    let yaml = OPEN_LISTENERS.replace(
        "backend:\n  kind: memory\n",
        "backend:\n  kind: postgres\n  postgres:\n    url_env: U\n    notifications: { enabled: false, url_env: L }\n",
    );
    assert_eq!(
        problems_without_secrets(&yaml),
        vec![
            "`backend.postgres.notifications.url`: not allowed when `backend.postgres.notifications.enabled` is false"
                .to_owned()
        ]
    );
}

fn problems_without_secrets(yaml: &str) -> Vec<String> {
    match CheckedConfig::of(config_of(yaml), Secrets::Skip, &nothing()) {
        Ok(_checked) => Vec::new(),
        Err(problems) => problems
            .problems()
            .iter()
            .map(ToString::to_string)
            .collect(),
    }
}
