use std::time::Duration;

use ostrel_auth::client::{ClientSecret, ClientSecretHash};
use ostrel_config::{ByteSize, CelExpression, ClusterConfig, ConfigDuration};
use ostrel_gateway_proto::ostrel::Jitter;

use super::*;
use crate::node_config::{CLIENT_ID, CLIENT_SECRET, CLIENT_SECRET_HASH, Extra, NodeConfig, Timing};
use crate::ports::Ports;

fn rendered(options: ConfigOptions, timing: Timing) -> ClusterConfig {
    let config = NodeConfig {
        cluster_name: "e2e-test".to_owned(),
        ports: Ports {
            data: 17_001,
            control: 17_002,
            ops: 17_003,
        },
        timing,
        control_issuer: "http://127.0.0.1:17004".to_owned(),
        control_jwks_uri: "http://127.0.0.1:17004/jwks".to_owned(),
        extra: Extra {
            options,
            ..Extra::default()
        },
    };
    let loaded = ClusterConfig::from_yaml(&config.render()).expect("the rendered config parses");
    loaded.validate().expect("the rendered config holds");
    loaded
}

fn other_client() -> ClientSpec {
    ClientSpec::with_secret("e2e-other", "other-secret").expect("a secret hashes")
}

#[test]
fn the_default_options_are_valid_for_the_default_timing() {
    assert_eq!(
        ConfigOptions::default().validate(&Timing::default()),
        Ok(())
    );
}

#[test]
fn the_default_options_register_the_one_client_every_cluster_has() {
    let options = ConfigOptions::default();

    assert_eq!(options.clients.len(), 1);
    assert_eq!(options.clients[0].id, CLIENT_ID);
    assert_eq!(options.clients[0].secret.as_deref(), Some(CLIENT_SECRET));
    assert_eq!(
        options.clients[0].secret_hash.as_deref(),
        Some(CLIENT_SECRET_HASH)
    );
}

#[test]
fn a_second_client_is_registered_with_the_hash_of_its_own_secret() {
    let options = ConfigOptions {
        clients: vec![ConfigOptions::default().clients.remove(0), other_client()],
        ..ConfigOptions::default()
    };

    let loaded = rendered(options, Timing::default());

    let clients = loaded.auth.client.expect("client auth").clients;
    assert_eq!(
        clients
            .iter()
            .map(|client| client.id.as_str())
            .collect::<Vec<_>>(),
        [CLIENT_ID, "e2e-other"]
    );
    let hash = clients[1]
        .methods
        .client_secret
        .as_ref()
        .expect("a secret method")
        .hash
        .clone();
    let ostrel_config::ClientSecretHash::Inline(phc) = hash else {
        panic!("the hash is inline");
    };
    let parsed = ClientSecretHash::parse(&phc).expect("a PHC string");
    assert!(parsed.verify(&ClientSecret::new("other-secret".to_owned())));
    assert!(!parsed.verify(&ClientSecret::new(CLIENT_SECRET.to_owned())));
}

#[test]
fn a_client_secret_that_is_empty_is_refused() {
    assert_eq!(
        ClientSpec::with_secret("e2e-other", "").err(),
        Some(OptionsError::EmptyClientSecret {
            client: "e2e-other".to_owned()
        })
    );
}

#[test]
fn two_clients_of_one_id_are_refused() {
    let options = ConfigOptions {
        clients: vec![other_client(), other_client()],
        ..ConfigOptions::default()
    };

    assert_eq!(
        options.validate(&Timing::default()),
        Err(OptionsError::DuplicateClient {
            client: "e2e-other".to_owned()
        })
    );
}

#[test]
fn no_client_at_all_is_refused() {
    let options = ConfigOptions {
        clients: Vec::new(),
        ..ConfigOptions::default()
    };

    assert_eq!(
        options.validate(&Timing::default()),
        Err(OptionsError::NoClients)
    );
}

#[test]
fn a_client_with_no_way_to_authenticate_is_refused() {
    let options = ConfigOptions {
        clients: vec![ClientSpec {
            id: "e2e-nobody".to_owned(),
            secret: None,
            secret_hash: None,
            federated: false,
            public_key: None,
            labels: Vec::new(),
        }],
        ..ConfigOptions::default()
    };

    assert_eq!(
        options.validate(&Timing::default()),
        Err(OptionsError::ClientWithoutMethod {
            client: "e2e-nobody".to_owned()
        })
    );
}

#[test]
fn the_authz_rules_a_scenario_sets_are_the_rules_of_the_config() {
    let options = ConfigOptions {
        authz: Authz {
            call: Authz::clients_only(&[CLIENT_ID]),
            serve: Authz::clients_only(&["e2e-other"]),
            cancel: Some("true".to_owned()),
        },
        ..ConfigOptions::default()
    };

    let authz = rendered(options, Timing::default()).auth.authz;

    assert_eq!(authz.default_call.as_str(), "client.id in ['e2e-client']");
    assert_eq!(authz.default_serve.as_str(), "client.id in ['e2e-other']");
    assert_eq!(authz.default_cancel.as_str(), "true");
}

#[test]
fn an_authz_rule_that_quotes_a_client_id_keeps_it_one_string() {
    assert_eq!(Authz::clients_only(&["it's"]), "client.id in ['it\\'s']");
}

#[test]
fn an_authz_rule_that_is_empty_is_refused() {
    let options = ConfigOptions {
        authz: Authz {
            call: String::new(),
            ..Authz::default()
        },
        ..ConfigOptions::default()
    };

    assert_eq!(
        options.validate(&Timing::default()),
        Err(OptionsError::EmptyAuthzRule { rule: "call" })
    );
}

#[test]
fn short_lived_tokens_are_the_token_ttl_of_the_config() {
    let options = ConfigOptions {
        token_ttl: Some(Duration::from_secs(5)),
        ..ConfigOptions::default()
    };

    let loaded = rendered(options, Timing::default());

    assert_eq!(
        loaded.auth.client.expect("client auth").token_ttl,
        ConfigDuration::from_secs(5)
    );
}

fn token_ttl_of(options: ConfigOptions) -> ConfigDuration {
    rendered(options, Timing::default())
        .auth
        .client
        .expect("client auth")
        .token_ttl
}

#[test]
fn a_cluster_on_a_manual_clock_that_sets_no_token_ttl_has_tokens_out_of_reach_of_the_clock() {
    let options = ConfigOptions {
        manual_clock: true,
        ..ConfigOptions::default()
    };

    assert_eq!(
        token_ttl_of(options),
        ConfigDuration::from_secs(TOKENS_OUT_OF_REACH_OF_THE_CLOCK.as_secs())
    );
}

#[test]
fn a_token_ttl_a_scenario_names_on_a_manual_clock_is_kept() {
    let options = ConfigOptions {
        manual_clock: true,
        token_ttl: Some(Duration::from_secs(5)),
        ..ConfigOptions::default()
    };

    assert_eq!(token_ttl_of(options), ConfigDuration::from_secs(5));
}

#[test]
fn a_cluster_on_the_real_clock_that_sets_no_token_ttl_keeps_the_config_s_own() {
    let own = token_ttl_of(ConfigOptions::default());

    assert_ne!(
        own,
        ConfigDuration::from_secs(TOKENS_OUT_OF_REACH_OF_THE_CLOCK.as_secs())
    );
}

#[test]
fn a_token_ttl_of_zero_is_refused() {
    let options = ConfigOptions {
        token_ttl: Some(Duration::ZERO),
        ..ConfigOptions::default()
    };

    assert_eq!(
        options.validate(&Timing::default()),
        Err(OptionsError::ZeroTokenTtl)
    );
}

#[test]
fn the_default_signing_keys_are_the_one_active_key_every_cluster_has() {
    let keys: Value = serde_json::from_str(&ConfigOptions::default().signing_keys_json())
        .expect("the signing keys are JSON");

    assert_eq!(keys["keys"].as_array().map(Vec::len), Some(1));
    assert_eq!(keys["keys"][0]["kid"], "sk-1");
    assert_eq!(keys["keys"][0]["status"], "active");
    assert!(keys["keys"][0]["jwk"]["d"].is_string());
}

#[test]
fn a_second_signing_key_is_listed_beside_the_first_and_a_verify_only_key_holds_no_private_part() {
    let options = ConfigOptions {
        signing_keys: vec![
            SigningKey::first(KeyStatus::Active),
            SigningKey::generated(KeyStatus::VerifyOnly).expect("a key generates"),
        ],
        ..ConfigOptions::default()
    };

    let keys: Value =
        serde_json::from_str(&options.signing_keys_json()).expect("the signing keys are JSON");

    assert_eq!(keys["keys"].as_array().map(Vec::len), Some(2));
    assert_eq!(keys["keys"][0]["status"], "active");
    assert_eq!(keys["keys"][1]["status"], "verify_only");
    assert!(keys["keys"][1]["jwk"]["d"].is_null());
    assert_eq!(options.validate(&Timing::default()), Ok(()));
}

#[test]
fn rotating_the_keys_promotes_the_second_and_demotes_the_first() {
    let first = SigningKey::first(KeyStatus::Active);
    let second = SigningKey::generated(KeyStatus::VerifyOnly).expect("a key generates");

    let rotated = vec![
        first.with_status(KeyStatus::VerifyOnly),
        second.with_status(KeyStatus::Active),
    ];

    let options = ConfigOptions {
        signing_keys: rotated,
        ..ConfigOptions::default()
    };
    let keys: Value =
        serde_json::from_str(&options.signing_keys_json()).expect("the signing keys are JSON");
    assert_eq!(keys["keys"][0]["status"], "verify_only");
    assert!(keys["keys"][0]["jwk"]["d"].is_null());
    assert_eq!(keys["keys"][1]["status"], "active");
    assert!(keys["keys"][1]["jwk"]["d"].is_string());
}

#[test]
fn signing_keys_with_no_active_key_are_refused() {
    let options = ConfigOptions {
        signing_keys: vec![SigningKey::first(KeyStatus::VerifyOnly)],
        ..ConfigOptions::default()
    };

    assert_eq!(
        options.validate(&Timing::default()),
        Err(OptionsError::NoActiveSigningKey)
    );
}

#[test]
fn signing_keys_with_two_active_keys_are_refused() {
    let options = ConfigOptions {
        signing_keys: vec![
            SigningKey::first(KeyStatus::Active),
            SigningKey::generated(KeyStatus::Active).expect("a key generates"),
        ],
        ..ConfigOptions::default()
    };

    assert_eq!(
        options.validate(&Timing::default()),
        Err(OptionsError::SeveralActiveSigningKeys)
    );
}

#[test]
fn two_signing_keys_of_one_key_id_are_refused() {
    let options = ConfigOptions {
        signing_keys: vec![
            SigningKey::first(KeyStatus::Active),
            SigningKey::first(KeyStatus::VerifyOnly),
        ],
        ..ConfigOptions::default()
    };

    assert_eq!(
        options.validate(&Timing::default()),
        Err(OptionsError::DuplicateSigningKey {
            kid: "sk-1".to_owned()
        })
    );
}

fn federated() -> ConfigOptions {
    let mut federation = Federation::of("e2e-federation", "e2e-federation-audience");
    federation.bind("http://127.0.0.1:17005", "http://127.0.0.1:17005/jwks");
    ConfigOptions {
        clients: vec![
            ConfigOptions::default().clients.remove(0),
            ClientSpec::federated("e2e-federated"),
        ],
        federation: Some(federation),
        ..ConfigOptions::default()
    }
}

#[test]
fn a_federated_issuer_is_trusted_and_maps_the_subject_of_its_assertion_to_a_client() {
    let loaded = rendered(federated(), Timing::default());

    let client = loaded.auth.client.expect("client auth");
    assert_eq!(client.federation.len(), 1);
    let entry = &client.federation[0];
    assert_eq!(entry.name, "e2e-federation");
    assert_eq!(entry.issuer, "http://127.0.0.1:17005");
    assert_eq!(
        entry.jwks_uri.as_deref(),
        Some("http://127.0.0.1:17005/jwks")
    );
    assert_eq!(entry.audience, "e2e-federation-audience");
    assert_eq!(entry.client_id.as_str(), "claims.sub");
    assert_eq!(client.clients[1].methods.federation, ["e2e-federation"]);
    assert!(client.clients[1].methods.client_secret.is_none());
}

#[test]
fn a_federation_no_client_lists_is_refused() {
    let mut options = federated();
    options.clients.pop();

    assert_eq!(
        options.validate(&Timing::default()),
        Err(OptionsError::FederationWithoutClient {
            federation: "e2e-federation".to_owned()
        })
    );
}

#[test]
fn a_federated_client_with_no_federation_is_refused() {
    let mut options = federated();
    options.federation = None;

    assert_eq!(
        options.validate(&Timing::default()),
        Err(OptionsError::FederatedClientWithoutFederation {
            client: "e2e-federated".to_owned()
        })
    );
}

#[test]
fn a_federation_that_names_no_issuer_yet_is_refused() {
    let mut options = federated();
    options.federation = Some(Federation::of("e2e-federation", "aud"));

    assert_eq!(
        options.validate(&Timing::default()),
        Err(OptionsError::FederationNotBound {
            federation: "e2e-federation".to_owned()
        })
    );
}

#[test]
fn control_principals_hold_the_roles_a_scenario_gives_them() {
    let options = ConfigOptions {
        control_principals: vec![
            ControlPrincipal::new("e2e-operator", ControlRole::Operator),
            ControlPrincipal::new("e2e-viewer", ControlRole::Viewer),
        ],
        ..ConfigOptions::default()
    };

    let roles = rendered(options, Timing::default())
        .auth
        .control
        .expect("control auth")
        .roles;

    assert_eq!(
        roles.admin.as_ref().map(CelExpression::as_str),
        Some("control.subject in ['e2e-admin']")
    );
    assert_eq!(
        roles.operator.as_ref().map(CelExpression::as_str),
        Some("control.subject in ['e2e-operator']")
    );
    assert_eq!(
        roles.viewer.as_ref().map(CelExpression::as_str),
        Some("control.subject in ['e2e-viewer']")
    );
}

#[test]
fn a_second_admin_joins_the_first_in_the_admin_role() {
    let options = ConfigOptions {
        control_principals: vec![ControlPrincipal::new("e2e-admin-two", ControlRole::Admin)],
        ..ConfigOptions::default()
    };

    let roles = rendered(options, Timing::default())
        .auth
        .control
        .expect("control auth")
        .roles;

    assert_eq!(
        roles.admin.as_ref().map(CelExpression::as_str),
        Some("control.subject in ['e2e-admin', 'e2e-admin-two']")
    );
    assert!(roles.operator.is_none());
}

#[test]
fn a_principal_listed_twice_is_refused() {
    let options = ConfigOptions {
        control_principals: vec![
            ControlPrincipal::new("e2e-operator", ControlRole::Operator),
            ControlPrincipal::new("e2e-operator", ControlRole::Viewer),
        ],
        ..ConfigOptions::default()
    };

    assert_eq!(
        options.validate(&Timing::default()),
        Err(OptionsError::DuplicateControlPrincipal {
            subject: "e2e-operator".to_owned()
        })
    );
}

#[test]
fn the_cluster_admin_cannot_be_given_a_lesser_role() {
    let options = ConfigOptions {
        control_principals: vec![ControlPrincipal::new(ADMIN_SUBJECT, ControlRole::Viewer)],
        ..ConfigOptions::default()
    };

    assert_eq!(
        options.validate(&Timing::default()),
        Err(OptionsError::AdminDemoted)
    );
}

#[test]
fn payload_limits_are_the_op_policy_defaults_of_the_config() {
    let options = ConfigOptions {
        limits: Limits {
            max_request_bytes: Some(1024),
            max_response_bytes: Some(2048),
        },
        ..ConfigOptions::default()
    };

    let policy = rendered(options, Timing::default()).defaults.op_policy;

    assert_eq!(policy.max_request_bytes, Some(ByteSize::from_bytes(1024)));
    assert_eq!(policy.max_response_bytes, Some(ByteSize::from_bytes(2048)));
}

#[test]
fn the_caps_a_scenario_sets_are_the_caps_of_the_config() {
    let options = ConfigOptions {
        caps: Caps {
            max_timeout: Some(Duration::from_secs(30)),
            max_retry_attempts: Some(3),
        },
        ..ConfigOptions::default()
    };

    let caps = rendered(options, Timing::default()).caps;

    assert_eq!(caps.max_timeout, ConfigDuration::from_secs(30));
    assert_eq!(caps.max_retry_attempts, 3);
}

#[test]
fn a_result_retention_is_the_retention_of_every_op_and_the_cap_that_allows_it() {
    let options = ConfigOptions {
        result_retention: Some(Duration::from_hours(240)),
        ..ConfigOptions::default()
    };

    let config = rendered(options, Timing::default());

    assert_eq!(
        config.defaults.op_policy.result_retention,
        Some(ConfigDuration::from_hours(240))
    );
    assert_eq!(
        config.caps.max_result_retention,
        ConfigDuration::from_hours(240)
    );
    assert_eq!(
        config.caps.max_timeout,
        ConfigDuration::from_secs(4 * 60 * 60)
    );
}

#[test]
fn a_result_retention_of_no_time_is_refused() {
    let options = ConfigOptions {
        result_retention: Some(Duration::ZERO),
        ..ConfigOptions::default()
    };

    assert_eq!(
        options.validate(&Timing::default()),
        Err(OptionsError::ZeroInterval {
            name: "result_retention"
        })
    );
}

#[test]
fn no_cap_leaves_the_caps_of_the_config() {
    let caps = rendered(ConfigOptions::default(), Timing::default()).caps;

    assert_eq!(caps.max_timeout, ConfigDuration::from_secs(4 * 60 * 60));
    assert_eq!(caps.max_retry_attempts, 10);
}

#[test]
fn a_cap_that_allows_nothing_is_refused() {
    let no_time = ConfigOptions {
        caps: Caps {
            max_timeout: Some(Duration::ZERO),
            max_retry_attempts: None,
        },
        ..ConfigOptions::default()
    };
    let no_attempt = ConfigOptions {
        caps: Caps {
            max_timeout: None,
            max_retry_attempts: Some(0),
        },
        ..ConfigOptions::default()
    };

    assert_eq!(
        no_time.validate(&Timing::default()),
        Err(OptionsError::ZeroInterval {
            name: "max_timeout"
        })
    );
    assert_eq!(
        no_attempt.validate(&Timing::default()),
        Err(OptionsError::ZeroLimit {
            limit: "max_retry_attempts"
        })
    );
}

#[test]
fn the_call_timeout_a_scenario_sets_is_the_op_policy_default_timeout() {
    let options = ConfigOptions {
        op_timeout: Some(Duration::from_mins(31)),
        ..ConfigOptions::default()
    };

    let policy = rendered(options, Timing::default()).defaults.op_policy;

    assert_eq!(policy.timeout, Some(ConfigDuration::from_secs(31 * 60)));
}

#[test]
fn a_call_timeout_that_is_no_time_at_all_is_refused() {
    let options = ConfigOptions {
        op_timeout: Some(Duration::ZERO),
        ..ConfigOptions::default()
    };

    assert_eq!(
        options.validate(&Timing::default()),
        Err(OptionsError::ZeroInterval { name: "op_timeout" })
    );
}

#[test]
fn no_call_timeout_leaves_the_policy_default_of_the_config() {
    let policy = rendered(ConfigOptions::default(), Timing::default())
        .defaults
        .op_policy;

    assert_eq!(policy.timeout, None);
}

#[test]
fn a_payload_limit_of_zero_is_refused() {
    let options = ConfigOptions {
        limits: Limits {
            max_request_bytes: Some(0),
            max_response_bytes: None,
        },
        ..ConfigOptions::default()
    };

    assert_eq!(
        options.validate(&Timing::default()),
        Err(OptionsError::ZeroLimit {
            limit: "max_request_bytes"
        })
    );
}

#[test]
fn the_drain_and_housekeeping_timing_a_scenario_sets_is_the_config() {
    let timing = Timing {
        drain_timeout: Duration::from_secs(3),
        stream_drain_grace: Duration::from_millis(500),
        shutdown_grace: Duration::from_millis(700),
        stop_grace: Some(Duration::from_secs(2)),
        wait_recheck_interval: Some(Duration::from_millis(300)),
        ..Timing::default()
    };

    let loaded = rendered(ConfigOptions::default(), timing);

    assert_eq!(loaded.node.drain_timeout, ConfigDuration::from_secs(3));
    assert_eq!(
        loaded.node.stream_drain_grace,
        ConfigDuration::from_millis(500)
    );
    assert_eq!(loaded.node.shutdown_grace, ConfigDuration::from_millis(700));
    assert_eq!(
        loaded.housekeeping.stop_grace,
        Some(ConfigDuration::from_secs(2))
    );
    assert_eq!(
        loaded.housekeeping.wait_recheck_interval,
        ConfigDuration::from_millis(300)
    );
}

#[test]
fn a_heartbeat_longer_than_a_third_of_the_lease_is_refused() {
    let timing = Timing {
        heartbeat_interval: Duration::from_secs(2),
        lease_ttl: Duration::from_secs(4),
        ..Timing::default()
    };

    assert_eq!(
        ConfigOptions::default().validate(&timing),
        Err(OptionsError::HeartbeatTooLong {
            heartbeat_interval: Duration::from_secs(2),
            lease_ttl: Duration::from_secs(4),
        })
    );
}

#[test]
fn an_interval_of_zero_is_refused() {
    let timing = Timing {
        reaper_interval: Duration::ZERO,
        ..Timing::default()
    };

    assert_eq!(
        ConfigOptions::default().validate(&timing),
        Err(OptionsError::ZeroInterval {
            name: "reaper_interval"
        })
    );
}

#[test]
fn a_cluster_reads_redis_time_unless_the_options_ask_for_a_manual_clock() {
    assert!(!ConfigOptions::default().manual_clock);
}

#[test]
fn the_size_a_result_may_have_to_be_cached_is_the_op_policy_default_of_the_config() {
    let options = ConfigOptions {
        max_cached_result_bytes: Some(1),
        ..ConfigOptions::default()
    };

    let policy = rendered(options, Timing::default()).defaults.op_policy;

    assert_eq!(
        policy.idempotency.max_cached_result_bytes,
        Some(ByteSize::from_bytes(1))
    );
}

#[test]
fn no_cached_result_size_leaves_the_policy_default_of_the_config() {
    let policy = rendered(ConfigOptions::default(), Timing::default())
        .defaults
        .op_policy;

    assert_eq!(policy.idempotency.max_cached_result_bytes, None);
}

#[test]
fn the_dedup_scope_a_scenario_names_is_the_op_policy_default_of_the_config() {
    let options = ConfigOptions {
        idempotency_scope: Some("\"shared\"".to_owned()),
        ..ConfigOptions::default()
    };

    let policy = rendered(options, Timing::default()).defaults.op_policy;

    assert_eq!(
        policy.idempotency.scope,
        Some(CelExpression::new("\"shared\""))
    );
    assert_eq!(policy.idempotency.max_cached_result_bytes, None);
}

#[test]
fn a_dedup_scope_and_a_cached_result_size_share_the_idempotency_default() {
    let options = ConfigOptions {
        idempotency_scope: Some("client.id".to_owned()),
        max_cached_result_bytes: Some(7),
        ..ConfigOptions::default()
    };

    let policy = rendered(options, Timing::default()).defaults.op_policy;

    assert_eq!(
        policy.idempotency.scope,
        Some(CelExpression::new("client.id"))
    );
    assert_eq!(
        policy.idempotency.max_cached_result_bytes,
        Some(ByteSize::from_bytes(7))
    );
}

#[test]
fn no_dedup_scope_leaves_the_policy_default_of_the_config() {
    let policy = rendered(ConfigOptions::default(), Timing::default())
        .defaults
        .op_policy;

    assert_eq!(policy.idempotency.scope, None);
}

#[test]
fn a_cached_result_size_of_zero_is_refused() {
    let options = ConfigOptions {
        max_cached_result_bytes: Some(0),
        ..ConfigOptions::default()
    };

    assert_eq!(
        options.validate(&Timing::default()),
        Err(OptionsError::ZeroLimit {
            limit: "max_cached_result_bytes"
        })
    );
}

fn retrying() -> RetrySpec {
    RetrySpec {
        max_attempts: 4,
        initial: Duration::from_secs(10),
        multiplier: 2,
        max: Duration::from_mins(1),
        jitter: Jitter::Equal,
        max_redeliveries: Some(1),
        prefer_different_responder: Some(true),
    }
}

#[test]
fn the_wait_a_scenario_sets_is_the_op_policy_default_of_the_config() {
    let unset = rendered(ConfigOptions::default(), Timing::default())
        .defaults
        .op_policy;
    let options = ConfigOptions {
        wait_for_responder: Some(Duration::from_mins(10)),
        ..ConfigOptions::default()
    };

    let set = rendered(options, Timing::default()).defaults.op_policy;

    assert_eq!(unset.wait_for_responder, None);
    assert_eq!(set.wait_for_responder, Some(ConfigDuration::from_secs(600)));
}

#[test]
fn the_group_limit_a_scenario_sets_is_the_op_policy_default_of_the_config() {
    let unset = rendered(ConfigOptions::default(), Timing::default())
        .defaults
        .op_policy;
    let options = ConfigOptions {
        group_max_in_flight: Some(1),
        ..ConfigOptions::default()
    };

    let set = rendered(options, Timing::default()).defaults.op_policy;

    assert_eq!(unset.group_max_in_flight, None);
    assert_eq!(set.group_max_in_flight, Some(1));
}

#[test]
fn a_group_limit_of_zero_makes_no_cluster() {
    let options = ConfigOptions {
        group_max_in_flight: Some(0),
        ..ConfigOptions::default()
    };

    assert_eq!(
        options.validate(&Timing::default()),
        Err(OptionsError::ZeroGroupLimit)
    );
}

#[test]
fn a_cluster_with_no_retry_sets_none_of_its_policy_fields() {
    let policy = rendered(ConfigOptions::default(), Timing::default())
        .defaults
        .op_policy;

    assert_eq!(policy.retry.max_attempts, None);
    assert_eq!(policy.max_redeliveries, None);
}

#[test]
fn the_retry_a_scenario_sets_is_the_op_policy_default_of_the_config() {
    let options = ConfigOptions {
        retry: Some(retrying()),
        ..ConfigOptions::default()
    };

    let policy = rendered(options, Timing::default()).defaults.op_policy;

    assert_eq!(policy.retry.max_attempts, Some(4));
    assert_eq!(
        policy.retry.backoff.initial,
        Some(ConfigDuration::from_secs(10))
    );
    assert_eq!(policy.retry.backoff.multiplier, Some(2.0));
    assert_eq!(
        policy.retry.backoff.max,
        Some(ConfigDuration::from_secs(60))
    );
    assert_eq!(policy.retry.backoff.jitter, Some(Jitter::Equal));
    assert_eq!(policy.retry.prefer_different_responder, Some(true));
    assert_eq!(policy.max_redeliveries, Some(1));
}

#[test]
fn a_retry_names_no_retry_on_so_that_the_ops_of_a_probe_are_never_retried() {
    let options = ConfigOptions {
        retry: Some(retrying()),
        ..ConfigOptions::default()
    };

    let policy = rendered(options, Timing::default()).defaults.op_policy;

    assert_eq!(policy.retry.retry_on, Vec::new());
}

#[test]
fn a_retry_that_leaves_the_optional_fields_unset_leaves_them_to_the_config() {
    let options = ConfigOptions {
        retry: Some(RetrySpec {
            max_redeliveries: None,
            prefer_different_responder: None,
            ..retrying()
        }),
        ..ConfigOptions::default()
    };

    let policy = rendered(options, Timing::default()).defaults.op_policy;

    assert_eq!(policy.max_redeliveries, None);
    assert_eq!(policy.retry.prefer_different_responder, None);
}

#[test]
fn a_retry_beside_the_other_defaults_keeps_them() {
    let options = ConfigOptions {
        retry: Some(retrying()),
        op_timeout: Some(Duration::from_mins(31)),
        ..ConfigOptions::default()
    };

    let policy = rendered(options, Timing::default()).defaults.op_policy;

    assert_eq!(policy.timeout, Some(ConfigDuration::from_secs(31 * 60)));
    assert_eq!(policy.retry.max_attempts, Some(4));
}

#[test]
fn a_valid_retry_is_accepted() {
    let options = ConfigOptions {
        retry: Some(retrying()),
        ..ConfigOptions::default()
    };

    assert_eq!(options.validate(&Timing::default()), Ok(()));
}

#[test]
fn a_retry_with_no_attempt_is_refused() {
    let options = ConfigOptions {
        retry: Some(RetrySpec {
            max_attempts: 0,
            ..retrying()
        }),
        ..ConfigOptions::default()
    };

    assert_eq!(
        options.validate(&Timing::default()),
        Err(OptionsError::RetryWithoutAttempts)
    );
}

#[test]
fn a_backoff_that_starts_at_no_time_at_all_is_refused() {
    let options = ConfigOptions {
        retry: Some(RetrySpec {
            initial: Duration::ZERO,
            ..retrying()
        }),
        ..ConfigOptions::default()
    };

    assert_eq!(
        options.validate(&Timing::default()),
        Err(OptionsError::ZeroInterval {
            name: "retry_backoff_initial"
        })
    );
}

#[test]
fn a_backoff_multiplier_below_one_is_refused() {
    let options = ConfigOptions {
        retry: Some(RetrySpec {
            multiplier: 0,
            ..retrying()
        }),
        ..ConfigOptions::default()
    };

    assert_eq!(
        options.validate(&Timing::default()),
        Err(OptionsError::BackoffMultiplierBelowOne)
    );
}

#[test]
fn a_backoff_that_ends_before_it_starts_is_refused() {
    let options = ConfigOptions {
        retry: Some(RetrySpec {
            max: Duration::from_secs(5),
            ..retrying()
        }),
        ..ConfigOptions::default()
    };

    assert_eq!(
        options.validate(&Timing::default()),
        Err(OptionsError::BackoffEndsBeforeItStarts {
            initial: Duration::from_secs(10),
            max: Duration::from_secs(5)
        })
    );
}

#[test]
fn the_attempt_timeout_a_scenario_sets_is_the_op_policy_default_attempt_timeout() {
    let options = ConfigOptions {
        attempt_timeout: Some(Duration::from_mins(2)),
        ..ConfigOptions::default()
    };

    let policy = rendered(options, Timing::default()).defaults.op_policy;

    assert_eq!(policy.attempt_timeout, Some(ConfigDuration::from_secs(120)));
}

#[test]
fn no_attempt_timeout_leaves_the_policy_default_of_the_config() {
    let policy = rendered(ConfigOptions::default(), Timing::default())
        .defaults
        .op_policy;

    assert_eq!(policy.attempt_timeout, None);
}

#[test]
fn an_attempt_timeout_beside_a_retry_keeps_both() {
    let options = ConfigOptions {
        attempt_timeout: Some(Duration::from_mins(2)),
        retry: Some(retrying()),
        ..ConfigOptions::default()
    };

    let policy = rendered(options, Timing::default()).defaults.op_policy;

    assert_eq!(policy.attempt_timeout, Some(ConfigDuration::from_secs(120)));
    assert_eq!(policy.retry.max_attempts, Some(4));
}

#[test]
fn an_attempt_timeout_that_is_no_time_at_all_is_refused() {
    let options = ConfigOptions {
        attempt_timeout: Some(Duration::ZERO),
        ..ConfigOptions::default()
    };

    assert_eq!(
        options.validate(&Timing::default()),
        Err(OptionsError::ZeroInterval {
            name: "attempt_timeout"
        })
    );
}

#[test]
fn a_cluster_that_retries_throttled_calls_names_it_in_the_op_policy_default() {
    let unset = rendered(ConfigOptions::default(), Timing::default())
        .defaults
        .op_policy;
    let options = ConfigOptions {
        retry_throttled: true,
        ..ConfigOptions::default()
    };

    let set = rendered(options, Timing::default()).defaults.op_policy;

    assert_eq!(unset.retry.retry_on, Vec::new());
    assert_eq!(
        set.retry.retry_on,
        vec![ostrel_gateway_proto::ostrel::RetryOn::Throttled]
    );
    assert_eq!(set.retry.max_attempts, Some(10));
}

#[test]
fn a_cluster_cannot_retry_throttled_calls_beside_a_retry_of_its_own() {
    let options = ConfigOptions {
        retry: Some(retrying()),
        retry_throttled: true,
        ..ConfigOptions::default()
    };

    assert_eq!(
        options.validate(&Timing::default()),
        Err(OptionsError::RetryThrottledBesideARetry)
    );
}

#[test]
fn the_progress_interval_a_scenario_sets_is_the_op_policy_default_progress_interval() {
    let options = ConfigOptions {
        progress_interval: Some(Duration::from_mins(1)),
        ..ConfigOptions::default()
    };

    let policy = rendered(options, Timing::default()).defaults.op_policy;

    assert_eq!(
        policy.progress_interval,
        Some(ConfigDuration::from_secs(60))
    );
}

#[test]
fn no_progress_interval_leaves_the_policy_default_of_the_config() {
    let policy = rendered(ConfigOptions::default(), Timing::default())
        .defaults
        .op_policy;

    assert_eq!(policy.progress_interval, None);
}

#[test]
fn a_progress_interval_beside_an_attempt_timeout_keeps_both() {
    let options = ConfigOptions {
        progress_interval: Some(Duration::from_mins(1)),
        attempt_timeout: Some(Duration::from_mins(2)),
        ..ConfigOptions::default()
    };

    let policy = rendered(options, Timing::default()).defaults.op_policy;

    assert_eq!(
        policy.progress_interval,
        Some(ConfigDuration::from_secs(60))
    );
    assert_eq!(policy.attempt_timeout, Some(ConfigDuration::from_secs(120)));
}

#[test]
fn a_progress_interval_that_is_no_time_at_all_is_refused() {
    let options = ConfigOptions {
        progress_interval: Some(Duration::ZERO),
        ..ConfigOptions::default()
    };

    assert_eq!(
        options.validate(&Timing::default()),
        Err(OptionsError::ZeroInterval {
            name: "progress_interval"
        })
    );
}

fn token_limits_of(options: ConfigOptions) -> (u32, u32) {
    let client = rendered(options, Timing::default())
        .auth
        .client
        .expect("client auth");
    (client.token_rate_per_second, client.token_burst)
}

#[test]
fn the_token_limits_a_scenario_names_are_the_limits_of_the_config() {
    let options = ConfigOptions {
        token_rate_per_second: Some(2),
        token_burst: Some(3),
        ..ConfigOptions::default()
    };

    assert_eq!(token_limits_of(options), (2, 3));
}

#[test]
fn a_scenario_that_names_no_token_limit_keeps_the_config_s_own() {
    assert_eq!(token_limits_of(ConfigOptions::default()), (20, 40));
}

#[test]
fn a_scenario_that_names_one_token_limit_keeps_the_config_s_own_for_the_other() {
    let rate = ConfigOptions {
        token_rate_per_second: Some(5),
        ..ConfigOptions::default()
    };
    let burst = ConfigOptions {
        token_burst: Some(7),
        ..ConfigOptions::default()
    };

    assert_eq!(
        (token_limits_of(rate), token_limits_of(burst)),
        ((5, 40), (20, 7))
    );
}

#[test]
fn a_client_with_labels_carries_them_in_its_registry_entry() {
    let options = ConfigOptions {
        clients: vec![
            ClientSpec::with_secret("e2e-labelled", "s3cret")
                .expect("a client")
                .labelled("tenant", "acme"),
        ],
        ..ConfigOptions::default()
    };

    let yaml = options.client_lines("KEYS");

    assert!(
        yaml.contains("      - id: e2e-labelled\n        labels:\n          tenant: 'acme'\n"),
        "{yaml}"
    );
}

#[test]
fn a_client_with_a_public_key_authenticates_with_private_key_jwt_and_its_entry_carries_the_inline_jwks()
 {
    let (private, public) = client_key_pair();
    let options = ConfigOptions {
        clients: vec![ClientSpec::with_public_key("e2e-signer", public.clone())],
        ..ConfigOptions::default()
    };

    let yaml = options.client_lines("KEYS");

    assert_eq!(options.validate(&Timing::default()), Ok(()));
    assert!(
        yaml.contains(&format!(
            "      - id: e2e-signer\n        methods:\n          private_key_jwt:\n            jwks: {}\n",
            json!({"keys": [public]})
        )),
        "{yaml}"
    );
    assert!(!yaml.contains("client_secret"), "{yaml}");
    assert!(
        !yaml.contains(&json!(private_member(&private)).to_string()),
        "the private member of the key is in the config: {yaml}"
    );
}

fn private_member(private: &str) -> String {
    let jwk: Value = serde_json::from_str(private).expect("a JWK");
    jwk["d"].as_str().expect("a private key has a d").to_owned()
}

#[test]
fn the_key_pair_of_a_client_is_one_key_whose_public_half_holds_no_private_member() {
    let (private, public) = client_key_pair();
    let private: Value = serde_json::from_str(&private).expect("a JWK");

    assert!(private["d"].is_string());
    assert!(public["d"].is_null());
    for member in ["kty", "crv", "x", "y", "kid"] {
        assert_eq!(private[member], public[member], "{member}");
    }
}

#[test]
fn a_rendered_config_with_a_private_key_jwt_client_loads() {
    let (_private, public) = client_key_pair();
    let options = ConfigOptions {
        clients: vec![ClientSpec::with_public_key("e2e-signer", public)],
        ..ConfigOptions::default()
    };

    let loaded = rendered(options, Timing::default());

    let clients = loaded.auth.client.expect("the client section").clients;
    assert_eq!(clients.len(), 1);
    assert!(clients[0].methods.private_key_jwt.is_some());
    assert!(clients[0].methods.client_secret.is_none());
}

#[test]
fn the_token_endpoint_a_scenario_names_is_the_one_the_config_names() {
    let options = ConfigOptions {
        token_endpoint: Some("http://127.0.0.1:17009/oauth2/token".to_owned()),
        ..ConfigOptions::default()
    };

    let yaml = options.client_lines("KEYS");

    assert!(
        yaml.contains("    token_endpoint: http://127.0.0.1:17009/oauth2/token\n"),
        "{yaml}"
    );
}

#[test]
fn with_no_token_endpoint_named_the_config_names_none() {
    assert!(
        !ConfigOptions::default()
            .client_lines("KEYS")
            .contains("token_endpoint")
    );
}

#[test]
fn the_encryption_a_scenario_asks_for_is_the_op_policy_default_of_the_config() {
    let unset = rendered(ConfigOptions::default(), Timing::default())
        .defaults
        .op_policy;
    let options = ConfigOptions {
        encrypt_payloads: true,
        ..ConfigOptions::default()
    };

    let set = rendered(options, Timing::default()).defaults.op_policy;

    assert_eq!(unset.encrypt_payloads, None);
    assert_eq!(set.encrypt_payloads, Some(true));
}

#[test]
fn the_instance_preference_a_scenario_sets_is_the_group_selection_default_of_the_config() {
    let unset = rendered(ConfigOptions::default(), Timing::default())
        .defaults
        .op_policy;
    let options = ConfigOptions {
        instance_preference: Some(InstancePreferenceOption {
            labels: vec![("zone".to_owned(), "b".to_owned())],
            wait: Duration::from_secs(2),
        }),
        ..ConfigOptions::default()
    };

    let set = rendered(options, Timing::default()).defaults.op_policy;

    assert_eq!(unset.group_selection.prefer_instance_labels.len(), 0);
    assert_eq!(
        set.group_selection.prefer_instance_labels,
        std::collections::BTreeMap::from([("zone".to_owned(), "b".to_owned())])
    );
    assert_eq!(
        set.group_selection.prefer_instance_wait,
        Some(ConfigDuration::from_secs(2))
    );
}
