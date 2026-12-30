use bytes::Bytes;
use ostrel_auth::cel::{Attributes, CelCompiler, CelLimits};
use ostrel_auth::control::{ControlPrincipal, ControlRole};
use ostrel_backend_memory::MemoryBackend;
use ostrel_config::ClusterConfig;
use ostrel_core::inspection::{Clearance, PayloadPart};
use ostrel_registry::ContractRules;
use ostrel_registry::op_policy::ClusterPolicy;
use ostrel_registry::pipeline::{PipelineError, PushMode, PushRequest};
use std::time::Duration;

use super::*;

const CLOCK_AT: i64 = 1_800_000_000_000_000;

/// The clock of every Backend of these tests: it stands still, so no assertion depends on the time they run.
fn manual_clock() -> Arc<ostrel_backend::ManualClock> {
    Arc::new(ostrel_backend::ManualClock::new(
        ostrel_values::Ts::try_from(CLOCK_AT).unwrap(),
    ))
}

const CONFIG: &str = "\
cluster:
  name: test-cluster
backend:
  kind: memory
listeners:
  - name: internal
    kind: grpc
    bind: 127.0.0.1:7700
";

/// The two endpoints of a node whose Backend holds no contract at all.
fn endpoints() -> (ContractCheck, ContractPush) {
    let config = ClusterConfig::from_yaml(CONFIG).expect("the fixture's config parses");
    let cel = CelCompiler::new(
        CelLimits::new(4096, 100_000, Duration::from_hours(1)).expect("the limits hold"),
    );
    let rules = Arc::new(ContractRules::new(
        ClusterPolicy::from_config(&config).expect("the default policy holds"),
        cel,
        config.listeners.clone(),
        config.quotas.clone(),
    ));
    let pipeline: &'static ContractPipeline = Box::leak(Box::new(
        ContractPipeline::new(
            Arc::clone(&rules),
            &config.registry.ownership,
            manual_clock(),
        )
        .expect("there is no ownership rule to compile"),
    ));
    let backend: &'static dyn Backend = Box::leak(Box::new(MemoryBackend::new(manual_clock())));
    let latest: &'static LatestRevisions = Box::leak(Box::new(LatestRevisions::new(rules)));
    contract_endpoints(ContractParts {
        pipeline,
        backend,
        latest,
    })
}

/// The payload read of a node whose Backend holds no call and no contract.
fn payload_of_an_empty_node()
-> impl Fn(PayloadAsked) -> ReadFuture<Result<Inspected, InspectionRefused>> {
    let config = ClusterConfig::from_yaml(CONFIG).expect("the fixture's config parses");
    let cel = CelCompiler::new(
        CelLimits::new(4096, 100_000, Duration::from_hours(1)).expect("the limits hold"),
    );
    let rules = Arc::new(ContractRules::new(
        ClusterPolicy::from_config(&config).expect("the default policy holds"),
        cel,
        config.listeners.clone(),
        config.quotas.clone(),
    ));
    let backend: &'static dyn Backend = Box::leak(Box::new(MemoryBackend::new(manual_clock())));
    let latest: &'static LatestRevisions = Box::leak(Box::new(LatestRevisions::new(rules)));
    payload_read(backend, latest, Arc::new(PayloadSeal::disabled()))
}

#[tokio::test]
async fn the_payload_read_hands_the_clearance_to_the_inspection_and_answers_its_refusal_as_an_answer()
 {
    let read = payload_of_an_empty_node();
    let call = CallId::generate();

    let not_an_admin = read((call, PayloadPart::Request, None, Clearance::NotAdmin)).await;
    let no_such_call = read((call, PayloadPart::Result, None, Clearance::Admin)).await;

    assert!(matches!(not_an_admin, Ok(Err(InspectionRefused::NotAdmin))));
    assert!(matches!(
        no_such_call,
        Ok(Err(InspectionRefused::NoSuchCall))
    ));
}

fn admin() -> ControlPrincipal {
    ControlPrincipal {
        subject: "an-operator".to_owned(),
        control: Attributes::default(),
        role: Some(ControlRole::Admin),
    }
}

fn upload() -> PushRequest {
    PushRequest {
        package: "acme.orders.v1".to_owned(),
        descriptor_set: Bytes::new(),
        mode: PushMode::Normal,
    }
}

#[tokio::test]
async fn a_check_runs_the_pipeline_against_what_the_node_holds() {
    let (check, _push) = endpoints();

    let checked = check.check(admin(), upload()).await;

    assert!(
        matches!(checked, Err(PipelineError::Link(_))),
        "an empty descriptor set links to nothing"
    );
}

#[tokio::test]
async fn a_push_runs_the_pipeline_against_what_the_node_holds() {
    let (_check, push) = endpoints();

    let pushed = push.push(admin(), upload()).await;

    assert!(
        matches!(pushed, Err(PipelineError::Link(_))),
        "an empty descriptor set links to nothing"
    );
}

mod audit_read {
    use std::num::NonZeroU32;

    use ostrel_core::audit::{
        AuditAction, AuditActor, AuditClock, AuditEntry, AuditFilter, AuditOutcome, AuditStorage,
        Cursor, Page,
    };
    use ostrel_values::Ts;

    use super::*;

    const AT: i64 = 1_800_000_000_000_000;

    fn first(limit: u32) -> Page {
        Page {
            after: None,
            limit: NonZeroU32::new(limit).unwrap(),
        }
    }

    fn entry(target: &str) -> AuditEntry {
        AuditEntry {
            action: AuditAction::ContractPushed,
            actor: AuditActor {
                surface: "admin_api".to_owned(),
                subject: "ann".to_owned(),
                client_id: String::new(),
                ip: "10.0.0.1".to_owned(),
            },
            target: target.to_owned(),
            details: vec![("detail", "compatible".to_owned())],
            outcome: AuditOutcome::Accepted,
            trace_id: String::new(),
            storage: AuditStorage::Always,
            span_id: String::new(),
        }
    }

    fn clock() -> AuditClock {
        Arc::new(|| Some(Ts::try_from(AT).unwrap()))
    }

    fn stored() -> Arc<AuditLog> {
        let backend: &'static dyn Backend = Box::leak(Box::new(MemoryBackend::new(Arc::new(
            ostrel_backend::ManualClock::new(Ts::try_from(AT).unwrap()),
        ))));
        Arc::new(AuditLog::stored_in(backend, clock()))
    }

    #[tokio::test]
    async fn the_read_lists_what_the_log_stored_newest_first_with_a_cursor_to_the_rest() {
        let log = stored();
        for target in ["acme.a.v1", "acme.b.v1", "acme.c.v1"] {
            log.record(entry(target));
        }
        log.finish(std::future::pending()).await;
        let read = audit_read(Arc::clone(&log));

        let page = read((AuditFilter::default(), first(2))).await.unwrap();

        assert_eq!(
            page.items
                .iter()
                .map(|record| record.target.as_str())
                .collect::<Vec<_>>(),
            ["acme.c.v1", "acme.b.v1"]
        );
        let rest = read((
            AuditFilter::default(),
            Page {
                after: page.next,
                limit: NonZeroU32::new(2).unwrap(),
            },
        ))
        .await
        .unwrap();
        assert_eq!(
            rest.items
                .iter()
                .map(|record| record.target.as_str())
                .collect::<Vec<_>>(),
            ["acme.a.v1"]
        );
        assert_eq!(rest.next, None);
    }

    #[tokio::test]
    async fn a_cursor_the_backend_did_not_issue_is_an_invalid_read() {
        let read = audit_read(stored());

        let refused = read((
            AuditFilter::default(),
            Page {
                after: Some(Cursor::try_from("not-a-cursor").unwrap()),
                limit: NonZeroU32::new(5).unwrap(),
            },
        ))
        .await
        .unwrap_err();

        assert_eq!(
            refused,
            ReadError::Invalid("the cursor was not issued by this listing".to_owned())
        );
    }

    #[tokio::test]
    async fn a_node_that_keeps_no_audit_records_in_the_backend_says_so() {
        let read = audit_read(Arc::new(AuditLog::log_only(clock())));

        let refused = read((AuditFilter::default(), first(5))).await.unwrap_err();

        assert_eq!(
            refused,
            ReadError::Unavailable(
                "audit records are not stored in the Backend; set `audit.store_in_backend`"
                    .to_owned()
            )
        );
    }
}

mod calls_read {
    use std::num::NonZeroU32;

    use ostrel_core::call_listing::{CallFilter, Cursor, Page};

    use super::*;

    fn read() -> impl Fn((CallFilter, Page)) -> ReadFuture<Paged<CallSummary>> {
        let backend: &'static dyn Backend = Box::leak(Box::new(MemoryBackend::new(manual_clock())));
        calls_read(backend)
    }

    fn page(after: Option<&str>) -> Page {
        Page {
            after: after.map(|text| Cursor::try_from(text).unwrap()),
            limit: NonZeroU32::new(10).unwrap(),
        }
    }

    #[tokio::test]
    async fn a_node_that_holds_no_calls_lists_none() {
        let listed = read()((CallFilter::default(), page(None))).await.unwrap();

        assert_eq!(
            listed,
            Paged {
                items: Vec::new(),
                next: None
            }
        );
    }

    #[tokio::test]
    async fn a_cursor_that_is_no_call_id_is_an_invalid_read() {
        let refused = read()((CallFilter::default(), page(Some("not-a-call-id"))))
            .await
            .unwrap_err();

        assert_eq!(
            refused,
            ReadError::Invalid("the cursor was not issued by this listing".to_owned())
        );
    }
}

mod registrations_read {
    use std::collections::BTreeMap;
    use std::num::NonZeroU32;

    use ostrel_backend::conformance::FaultyBackend;
    use ostrel_core::audit::Cursor;
    use ostrel_gateway_proto::identifiers::{GroupName, OpId, RegId};
    use ostrel_values::NodeId;

    use super::*;

    const CREATE: &str = "acme.orders.v1.Orders/Create";

    fn page(after: Option<&str>) -> Page {
        Page {
            after: after.map(|text| Cursor::try_from(text).unwrap()),
            limit: NonZeroU32::new(10).unwrap(),
        }
    }

    fn registration(node_id: NodeId) -> ostrel_backend::types::Registration {
        ostrel_backend::types::Registration {
            reg_id: RegId::generate(),
            client_id: "orders-app".to_owned(),
            session_id: ostrel_backend::types::SessionId::try_from("s1").unwrap(),
            node_id,
            group: "blue".parse::<GroupName>().unwrap(),
            ops: vec![CREATE.parse::<OpId>().unwrap()],
            capacity: 2,
            labels: BTreeMap::new(),
            lease_ttl: Duration::from_secs(30),
            sdk: Some("ostrel-rust/1.4.2".to_owned()),
        }
    }

    #[tokio::test]
    async fn the_read_lists_what_the_backend_holds_for_the_node_asked_about() {
        let backend: &'static dyn Backend = Box::leak(Box::new(MemoryBackend::new(manual_clock())));
        let (here, there) = (NodeId::generate(), NodeId::generate());
        let on_here = registration(here);
        backend.register(on_here.clone()).await.unwrap();
        backend.register(registration(there)).await.unwrap();

        let listed = registrations_read(backend)((
            RegFilter {
                node: Some(here),
                ..RegFilter::default()
            },
            page(None),
        ))
        .await
        .unwrap();

        assert_eq!(
            listed
                .items
                .iter()
                .map(|info| info.registration.clone())
                .collect::<Vec<_>>(),
            vec![on_here]
        );
    }

    #[tokio::test]
    async fn a_cursor_that_is_no_reg_id_is_an_invalid_read() {
        let backend: &'static dyn Backend = Box::leak(Box::new(MemoryBackend::new(manual_clock())));

        let refused = registrations_read(backend)((RegFilter::default(), page(Some("nope"))))
            .await
            .unwrap_err();

        assert_eq!(
            refused,
            ReadError::Invalid("the cursor was not issued by this listing".to_owned())
        );
    }

    #[tokio::test]
    async fn a_backend_that_did_not_answer_is_an_unavailable_read() {
        let faulty = Box::leak(Box::new(FaultyBackend::new(MemoryBackend::new(
            manual_clock(),
        ))));
        faulty.faults().make_unavailable(1);
        let backend: &'static dyn Backend = faulty;

        let refused = registrations_read(backend)((RegFilter::default(), page(None)))
            .await
            .unwrap_err();

        assert_eq!(
            refused,
            ReadError::Unavailable("the Backend did not answer".to_owned())
        );
    }
}

mod nodes_read {
    use std::num::NonZeroU32;

    use ostrel_backend::conformance::FaultyBackend;
    use ostrel_backend::types::NodeInfo;
    use ostrel_core::audit::Cursor;
    use ostrel_values::{NodeId, Ts};

    use super::*;

    fn page(after: Option<&str>, limit: u32) -> Page {
        Page {
            after: after.map(|text| Cursor::try_from(text).unwrap()),
            limit: NonZeroU32::new(limit).unwrap(),
        }
    }

    fn node(version: &str) -> NodeInfo {
        NodeInfo {
            node_id: NodeId::generate(),
            version: version.to_owned(),
            started_at: Ts::try_from(1_800_000_000_000_000).unwrap(),
            counts: None,
            lease_ends_at: None,
        }
    }

    #[tokio::test]
    async fn the_read_pages_the_nodes_the_backend_lists_by_node_id() {
        let backend: &'static dyn Backend = Box::leak(Box::new(MemoryBackend::new(manual_clock())));
        let mut nodes = vec![node("1.0.0"), node("1.1.0"), node("1.2.0")];
        for node in &nodes {
            backend
                .node_heartbeat(node, Duration::from_secs(30))
                .await
                .unwrap();
        }
        nodes.sort_by_key(|node| node.node_id.to_string());

        let first = nodes_read(backend)(page(None, 2)).await.unwrap();
        let cursor = first.nodes.next.clone().unwrap();
        let second = nodes_read(backend)(page(Some(cursor.as_str()), 2))
            .await
            .unwrap();

        let leased = |nodes: &[NodeInfo]| {
            nodes
                .iter()
                .map(|node| NodeInfo {
                    lease_ends_at: Some(Ts::try_from(first.at.unix_micros() + 30_000_000).unwrap()),
                    ..node.clone()
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(first.nodes.items, leased(&nodes[..2]));
        assert_eq!(cursor.as_str(), nodes[1].node_id.to_string());
        assert_eq!(second.nodes.items, leased(&nodes[2..]));
        assert_eq!(second.nodes.next, None);
        assert_eq!(
            second.at, first.at,
            "the manual clock of the Backend stands still"
        );
    }

    #[tokio::test]
    async fn a_backend_that_did_not_answer_is_an_unavailable_read() {
        let faulty = Box::leak(Box::new(FaultyBackend::new(MemoryBackend::new(
            manual_clock(),
        ))));
        faulty.faults().make_unavailable(1);
        let backend: &'static dyn Backend = faulty;

        let refused = nodes_read(backend)(page(None, 10)).await.unwrap_err();

        assert_eq!(
            refused,
            ReadError::Unavailable("the Backend did not answer".to_owned())
        );
    }
}

mod listeners_read {
    use std::num::NonZeroU32;

    use ostrel_core::audit::Cursor;

    use super::*;

    fn listener(name: &str) -> ListenerConfig {
        ClusterConfig::from_yaml(&format!(
            "cluster: {{ name: t }}\nbackend: {{ kind: memory }}\nlisteners:\n  - {{ name: {name}, kind: grpc, bind: '127.0.0.1:7700' }}\n"
        ))
        .expect("the fixture's config parses")
        .listeners
        .remove(0)
    }

    fn page(after: Option<&str>, limit: u32) -> Page {
        Page {
            after: after.map(|text| Cursor::try_from(text).unwrap()),
            limit: NonZeroU32::new(limit).unwrap(),
        }
    }

    #[tokio::test]
    async fn the_read_pages_the_configured_listeners_by_name() {
        let listeners: Arc<[ListenerConfig]> =
            vec![listener("web"), listener("admin"), listener("mesh")].into();

        let first = listeners_read(Arc::clone(&listeners))(page(None, 2))
            .await
            .unwrap();
        let second = listeners_read(listeners)(page(Some("mesh"), 2))
            .await
            .unwrap();

        assert_eq!(first.items, vec![listener("admin"), listener("mesh")]);
        assert_eq!(first.next.unwrap().as_str(), "mesh");
        assert_eq!(second.items, vec![listener("web")]);
        assert_eq!(second.next, None);
    }
}

mod clients_read {
    use std::time::Duration;

    use ostrel_auth::cel::{CelCompiler, CelLimits};
    use ostrel_auth::client::{
        AccessTokenSettings, AccessTokens, ClientAuth, ClientAuthMethod, ClientRegistry,
        Federation, JwksRefreshPolicy, SigningKeySet,
    };
    use ostrel_config::SecretSource;

    use super::*;

    fn page(limit: u32) -> Page {
        Page {
            after: None,
            limit: std::num::NonZeroU32::new(limit).unwrap(),
        }
    }

    #[tokio::test]
    async fn a_node_with_no_client_auth_lists_no_client() {
        let page = clients_read(None)(page(10)).await.unwrap();

        assert_eq!(page.items, Vec::new());
        assert_eq!(page.next, None);
    }

    fn auth_of_two_clients() -> Arc<ClientAuth> {
        let config = ClusterConfig::from_yaml(
            "cluster:\n  name: test-cluster\nbackend:\n  kind: memory\nlisteners:\n  - name: internal\n    kind: grpc\n    bind: 127.0.0.1:7700\nauth:\n  client:\n    issuer: https://ostrel.internal.acme.com\n    signing_keys_env: OSTREL_SIGNING_KEYS\n    clients:\n      - id: billing\n        labels: { team: payments }\n        methods:\n          client_secret:\n            hash: '$argon2id$v=19$m=65536,t=2,p=1$gZiV/M1gPc22ElAH/Jh1Hw$CWOrkoo7oJBQ/iyh7uJ0LO2aLEfrHwTWllSAxT0zRno'\n      - id: reports\n        enabled: false\n",
        )
        .unwrap();
        let client = config.auth.client.unwrap();
        let nothing = SecretSource {
            env_var: &|_| None,
            read_file: &|_| Err(std::io::Error::other("no secret files in these tests")),
        };
        let registry = ClientRegistry::load(
            &client,
            |_| Ok(Vec::new()),
            |_| Err(std::io::Error::other("no registry files in these tests")),
            &nothing,
        )
        .unwrap();
        let keys = SigningKeySet::from_json(
            br#"{"keys":[{"kid":"sk-1","status":"active","jwk":{"kty":"EC","crv":"P-256","x":"ZB0md2npgeeb7K35D6Oy_KQGIJm8n0O-dSN17ECY1g4","y":"mDLYHogWVoDB_F8kP7DS6-JQULUDP_NCVWruFsZKxdw","d":"vl_hWlSc_IQjocmMpRu2DpJPG07SjqFxpVwyKxMoWnc"}}]}"#,
        )
        .unwrap();
        let settings = AccessTokenSettings::from_config(&client, "test-cluster").unwrap();
        let cel = CelCompiler::new(
            CelLimits::new(4096, 100_000, Duration::from_hours(1)).expect("the limits hold"),
        );
        let federation = Federation::new(
            Vec::new(),
            &cel,
            JwksRefreshPolicy::new(Duration::from_mins(10), Duration::from_secs(30)).unwrap(),
        )
        .unwrap();
        Arc::new(ClientAuth::new(
            registry,
            AccessTokens::new(settings, keys),
            federation,
        ))
    }

    #[tokio::test]
    async fn a_node_lists_the_clients_of_its_registry_by_id() {
        let page = clients_read(Some(auth_of_two_clients()))(page(1))
            .await
            .unwrap();

        let listed: Vec<_> = page
            .items
            .iter()
            .map(|client| {
                (
                    client.id.as_str(),
                    client.enabled,
                    client.labels.get("team").map(String::as_str),
                    client.methods.clone(),
                )
            })
            .collect();
        assert_eq!(
            listed,
            vec![(
                "billing",
                true,
                Some("payments"),
                vec![ClientAuthMethod::ClientSecret]
            )]
        );
        assert!(page.next.is_some(), "the second client is on the next page");
    }
}

mod dedup_read {
    use ostrel_backend::conformance::FaultyBackend;

    use super::*;

    const CREATE: &str = "acme.orders.v1.Orders/Create";

    fn query() -> (OpId, String, String) {
        (CREATE.parse().unwrap(), "acme".to_owned(), "k".to_owned())
    }

    #[tokio::test]
    async fn a_key_the_backend_holds_no_record_for_reads_as_none() {
        let backend: &'static dyn Backend = Box::leak(Box::new(MemoryBackend::new(manual_clock())));

        let found = dedup_read(backend)(query()).await.unwrap();

        assert_eq!(found, None);
    }

    #[tokio::test]
    async fn a_backend_that_did_not_answer_is_an_unavailable_read() {
        let faulty = Box::leak(Box::new(FaultyBackend::new(MemoryBackend::new(
            manual_clock(),
        ))));
        faulty.faults().make_unavailable(1);
        let backend: &'static dyn Backend = faulty;

        let refused = dedup_read(backend)(query()).await.unwrap_err();

        assert_eq!(
            refused,
            ReadError::Unavailable("the Backend did not answer".to_owned())
        );
    }
}

#[derive(Clone, Default)]
struct Logs(Arc<std::sync::Mutex<Vec<u8>>>);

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
    /// The `(level, msg, read, error)` of every line logged while `run` ran.
    fn during<T>(run: impl FnOnce() -> T) -> (T, Vec<(String, String, String, String)>) {
        let logs = Self::default();
        let subscriber = crate::telemetry::json_subscriber(
            tracing_subscriber::filter::LevelFilter::INFO,
            logs.clone(),
        );
        let result = tracing::subscriber::with_default(subscriber, run);
        let written = String::from_utf8(
            logs.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone(),
        )
        .unwrap();
        let text =
            |line: &serde_json::Value, key: &str| line[key].as_str().unwrap_or_default().to_owned();
        let lines = written
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .map(|line| {
                (
                    text(&line, "level"),
                    text(&line, "msg"),
                    text(&line, "read"),
                    text(&line, "error"),
                )
            })
            .collect();
        (result, lines)
    }
}

mod read_failure {
    use ostrel_backend::{ShardIndex, ShardUnanswered};

    use super::*;

    fn source() -> Box<dyn std::error::Error + Send + Sync> {
        "the connection broke".into()
    }

    #[test]
    fn a_cursor_the_backend_refuses_is_the_callers_mistake() {
        let error = BackendError::Invalid {
            detail: "bad cursor".to_owned(),
        };

        assert_eq!(
            listing_failure(&error, "the calls"),
            ReadError::Invalid("the cursor was not issued by this listing".to_owned())
        );
    }

    #[test]
    fn a_backend_that_did_not_answer_is_unavailable_whether_or_not_it_executed() {
        for error in [
            BackendError::NotExecuted { source: source() },
            BackendError::Ambiguous { source: source() },
        ] {
            assert_eq!(
                read_failure(&error, "the calls"),
                ReadError::Unavailable("the Backend did not answer".to_owned())
            );
        }
    }

    #[test]
    fn a_shard_that_did_not_answer_is_named_instead_of_the_backend() {
        for error in [
            BackendError::NotExecuted {
                source: ShardUnanswered::new(ShardIndex::new(1), source()).into(),
            },
            BackendError::Ambiguous {
                source: ShardUnanswered::new(ShardIndex::new(1), source()).into(),
            },
        ] {
            assert_eq!(
                read_failure(&error, "the counts"),
                ReadError::Unavailable("shard 1 did not answer".to_owned())
            );
        }
    }

    #[test]
    fn any_other_failure_is_internal_and_names_the_read_but_not_the_cause() {
        for error in [
            BackendError::Internal { source: source() },
            BackendError::Conflict {
                detail: "a secret detail".to_owned(),
            },
        ] {
            assert_eq!(
                read_failure(&error, "the calls"),
                ReadError::Internal("the calls could not be read".to_owned())
            );
        }
    }

    #[test]
    fn an_internal_failure_logs_its_cause_at_error_with_the_name_of_the_read() {
        for (error, cause) in [
            (
                BackendError::Internal { source: source() },
                "the connection broke",
            ),
            (
                BackendError::Conflict {
                    detail: "a stale sequence".to_owned(),
                },
                "a stale sequence",
            ),
        ] {
            let (reported, logged) = Logs::during(|| read_failure(&error, "the calls"));

            assert_eq!(
                reported,
                ReadError::Internal("the calls could not be read".to_owned())
            );
            assert_eq!(logged.len(), 1, "{logged:?}");
            let (level, msg, read, error) = &logged[0];
            assert_eq!(
                (level.as_str(), msg.as_str(), read.as_str()),
                ("ERROR", "an Admin API read failed", "the calls")
            );
            assert!(error.contains(cause), "{error}");
        }
    }

    #[test]
    fn a_failure_that_is_not_internal_logs_nothing() {
        for error in [
            BackendError::Invalid {
                detail: "bad".to_owned(),
            },
            BackendError::NotExecuted { source: source() },
        ] {
            let (_reported, logged) = Logs::during(|| read_failure(&error, "the calls"));

            assert_eq!(logged, Vec::new());
        }
    }

    #[test]
    fn a_single_read_the_backend_refuses_does_not_blame_a_cursor() {
        let error = BackendError::Invalid {
            detail: "bad key".to_owned(),
        };

        assert_eq!(
            read_failure(&error, "the dedup record"),
            ReadError::Invalid("the Backend refused to read the dedup record".to_owned())
        );
    }
}

mod config_read {
    use super::*;

    #[tokio::test]
    async fn the_read_answers_the_config_the_node_started_on_every_time() {
        let canonical =
            Arc::new(CanonicalConfig::of(&ClusterConfig::from_yaml(CONFIG).unwrap()).unwrap());
        let read = config_read(Arc::clone(&canonical));

        assert_eq!(read(()).await, Ok(CanonicalConfig::clone(&canonical)));
        assert_eq!(read(()).await, Ok(CanonicalConfig::clone(&canonical)));
    }
}

mod contracts_read {
    use std::num::NonZeroU32;

    use ostrel_core::call_listing::Page;

    use super::*;

    pub(super) fn empty_latest() -> &'static LatestRevisions {
        let config = ClusterConfig::from_yaml(CONFIG).expect("the fixture's config parses");
        let cel = CelCompiler::new(
            CelLimits::new(4096, 100_000, Duration::from_hours(1)).expect("the limits hold"),
        );
        let rules = Arc::new(ContractRules::new(
            ClusterPolicy::from_config(&config).expect("the default policy holds"),
            cel,
            config.listeners.clone(),
            config.quotas.clone(),
        ));
        Box::leak(Box::new(LatestRevisions::new(rules)))
    }

    #[tokio::test]
    async fn a_node_that_holds_no_contract_lists_none_and_finds_none() {
        let latest = empty_latest();
        let page = Page {
            after: None,
            limit: NonZeroU32::new(50).unwrap(),
        };

        let listed = contracts_read(latest)(page).await.unwrap();
        let found = contract_read(latest)("acme.orders.v1".parse().unwrap())
            .await
            .unwrap();

        assert!(listed.items.is_empty());
        assert_eq!(listed.next, None);
        assert!(found.is_none());
    }
}

mod revisions_read {
    use std::num::NonZeroU32;

    use bytes::Bytes;
    use ostrel_backend::conformance::FaultyBackend;
    use ostrel_backend::types::{RevisionWrite, Seq};
    use ostrel_core::audit::Cursor;
    use ostrel_gateway_proto::canonical_descriptor_set::ContentHash;

    use super::*;

    fn package() -> ContractPackage {
        "acme.orders.v1".parse().unwrap()
    }

    fn page(after: Option<&str>, limit: u32) -> Page {
        Page {
            after: after.map(|text| Cursor::try_from(text).unwrap()),
            limit: NonZeroU32::new(limit).unwrap(),
        }
    }

    async fn push(backend: &dyn Backend, hash_digit: usize) {
        let seq = backend.contracts(Seq::ZERO).await.unwrap().seq;
        let hash: ContentHash = format!("sha256:{}", format!("{hash_digit:x}").repeat(64))
            .parse()
            .unwrap();
        backend
            .put_revision(
                RevisionWrite {
                    package: package(),
                    content_hash: hash,
                    descriptor_set: Bytes::from_static(b"not a descriptor set"),
                    pushed_by: "orders-team".to_owned(),
                    forced: false,
                    change_summary: String::new(),
                },
                seq,
            )
            .await
            .unwrap();
    }

    fn memory() -> &'static dyn Backend {
        Box::leak(Box::new(MemoryBackend::new(manual_clock())))
    }

    #[tokio::test]
    async fn the_read_pages_the_history_by_revision_number_so_that_ten_follows_nine() {
        let backend = memory();
        for digit in 0..11 {
            push(backend, digit).await;
        }

        let first = revisions_read(backend)((package(), page(None, 10)))
            .await
            .unwrap()
            .unwrap();
        let cursor = first.next.clone().unwrap();
        let second = revisions_read(backend)((package(), page(Some(cursor.as_str()), 10)))
            .await
            .unwrap()
            .unwrap();

        let numbers = |paged: &Paged<RevisionMeta>| -> Vec<u32> {
            paged.items.iter().map(|meta| meta.revision.get()).collect()
        };
        assert_eq!(numbers(&first), (1..=10).collect::<Vec<_>>());
        assert_eq!(cursor.as_str(), "0000000010");
        assert_eq!(numbers(&second), vec![11]);
        assert_eq!(second.next, None);
    }

    #[tokio::test]
    async fn a_package_the_backend_holds_nothing_of_has_no_history_and_no_revision() {
        let backend = memory();
        let latest = contracts_read::empty_latest();

        let history = revisions_read(backend)((package(), page(None, 10)))
            .await
            .unwrap();
        let revision = revision_read(backend, latest)((package(), RevisionNumber::FIRST))
            .await
            .unwrap();

        assert!(history.is_none());
        assert!(revision.is_none());
    }

    #[tokio::test]
    async fn a_backend_that_did_not_answer_is_an_unavailable_read() {
        let faulty = Box::leak(Box::new(FaultyBackend::new(MemoryBackend::new(
            manual_clock(),
        ))));
        faulty.faults().make_unavailable(1);
        let backend: &'static dyn Backend = faulty;

        let refused = revisions_read(backend)((package(), page(None, 10)))
            .await
            .unwrap_err();

        assert_eq!(
            refused,
            ReadError::Unavailable("the Backend did not answer".to_owned())
        );
    }
}

mod diff_failure {
    use super::*;

    fn source() -> Box<dyn std::error::Error + Send + Sync> {
        "the Backend said so".into()
    }

    #[test]
    fn a_revision_that_does_not_read_is_a_conflict_that_names_it_and_its_cause_stays_in_the_node() {
        for revision in [1, 7] {
            let failure = diff_failure(&DiffError::Unreadable {
                revision: RevisionNumber::try_from(revision).unwrap(),
                cause: "the Op Policy of acme.orders.v1.Orders/Create does not resolve".to_owned(),
            });

            assert_eq!(
                failure,
                ReadError::Conflict(format!(
                    "revision {revision} does not read under this node's config, so it cannot be compared"
                ))
            );
        }
    }

    #[test]
    fn a_revision_that_does_not_read_logs_its_cause_at_error() {
        let (_reported, logged) = Logs::during(|| {
            diff_failure(&DiffError::Unreadable {
                revision: RevisionNumber::try_from(2).unwrap(),
                cause: "the Op Policy of acme.orders.v1.Orders/Create does not resolve".to_owned(),
            })
        });

        assert_eq!(logged.len(), 1, "{logged:?}");
        let (level, msg, read, error) = &logged[0];
        assert_eq!(
            (level.as_str(), msg.as_str(), read.as_str()),
            ("ERROR", "an Admin API read failed", "the revisions")
        );
        assert!(
            error.contains("the Op Policy of acme.orders.v1.Orders/Create does not resolve"),
            "{error}"
        );
    }

    #[test]
    fn a_backend_failure_is_reported_as_every_read_reports_it() {
        for (error, reported) in [
            (
                BackendError::NotExecuted { source: source() },
                ReadError::Unavailable("the Backend did not answer".to_owned()),
            ),
            (
                BackendError::Internal { source: source() },
                ReadError::Internal("the revisions could not be read".to_owned()),
            ),
        ] {
            assert_eq!(diff_failure(&DiffError::Backend(error)), reported);
        }
    }
}

mod write_failure {
    use super::*;

    fn source() -> Box<dyn std::error::Error + Send + Sync> {
        "the connection broke".into()
    }

    #[test]
    fn a_backend_that_did_not_execute_the_write_is_unavailable() {
        assert_eq!(
            write_failure(
                &BackendError::NotExecuted { source: source() },
                "the cancel"
            ),
            WriteError::Unavailable("the Backend did not answer".to_owned())
        );
    }

    #[test]
    fn a_backend_that_may_have_executed_the_write_is_unconfirmed_and_names_the_write() {
        assert_eq!(
            write_failure(&BackendError::Ambiguous { source: source() }, "the cancel"),
            WriteError::Unconfirmed(
                "the Backend did not confirm the cancel: it may have been applied, so check before repeating it"
                    .to_owned()
            )
        );
    }

    #[test]
    fn a_backend_failure_of_its_own_is_unconfirmed_since_it_may_follow_an_applied_write() {
        assert_eq!(
            write_failure(&BackendError::Internal { source: source() }, "the cancel"),
            WriteError::Unconfirmed(
                "the Backend did not confirm the cancel: it may have been applied, so check before repeating it"
                    .to_owned()
            )
        );
    }

    #[test]
    fn a_conflict_or_an_invalid_write_is_internal_and_names_the_write_but_not_the_cause() {
        for error in [
            BackendError::Conflict {
                detail: "a secret detail".to_owned(),
            },
            BackendError::Invalid {
                detail: "a secret detail".to_owned(),
            },
        ] {
            assert_eq!(
                write_failure(&error, "the cancel"),
                WriteError::Internal("the cancel could not be made".to_owned())
            );
        }
    }
}

mod cancel_write {
    use super::*;

    #[tokio::test]
    async fn a_call_the_backend_does_not_hold_answers_none() {
        let backend: &'static dyn Backend = Box::leak(Box::new(MemoryBackend::new(manual_clock())));
        let write = cancel_write(backend);
        let unknown: CallId = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01".parse().unwrap();
        let reason = CancelReason::try_from("no longer needed".to_owned()).unwrap();

        let answered = write((unknown, "olga".to_owned(), reason)).await;

        assert_eq!(answered, Ok(None));
    }
}

mod delete_contract_write {
    use super::*;

    #[test]
    fn a_deletion_the_backend_finds_invalid_is_a_fault_of_the_node_and_keeps_its_cause_from_the_caller()
     {
        let invalid = BackendError::Invalid {
            detail: "a deletion of 4 ops across 4 shards at a command timeout of 1s cannot be bounded by a lease"
                .to_owned(),
        };

        assert_eq!(
            deletion_error(DeleteError::Backend(invalid)),
            Err(WriteError::Internal(
                "the deletion could not be made".to_owned()
            ))
        );
    }

    #[test]
    fn a_deletion_of_too_many_ops_is_invalid_and_says_how_many_and_how_many_are_taken() {
        assert_eq!(
            deletion_error(DeleteError::TooManyOps {
                ops: 33,
                budget: 32
            }),
            Err(WriteError::Invalid(
                "a deletion of 33 ops is more than the 32 that its closures are bounded for"
                    .to_owned()
            ))
        );
    }

    #[test]
    fn any_other_failure_of_a_deletion_is_told_as_every_write_failure_is() {
        let conflict = || BackendError::Conflict {
            detail: "a rival".to_owned(),
        };

        assert_eq!(
            deletion_error(DeleteError::Backend(conflict())),
            Err(write_failure(&conflict(), "the deletion"))
        );
    }

    #[tokio::test]
    async fn a_package_the_node_does_not_hold_is_not_found() {
        let config = ClusterConfig::from_yaml(CONFIG).expect("the fixture's config parses");
        let cel = CelCompiler::new(
            CelLimits::new(4096, 100_000, Duration::from_hours(1)).expect("the limits hold"),
        );
        let rules = Arc::new(ContractRules::new(
            ClusterPolicy::from_config(&config).expect("the default policy holds"),
            cel,
            config.listeners.clone(),
            config.quotas.clone(),
        ));
        let backend: &'static dyn Backend = Box::leak(Box::new(MemoryBackend::new(manual_clock())));
        let latest: &'static LatestRevisions = Box::leak(Box::new(LatestRevisions::new(rules)));
        let write = delete_contract_write(backend, latest);

        let answered = write("acme.orders.v1".parse().unwrap()).await;

        assert_eq!(answered, Ok(ContractDeletion::NotFound));
    }
}

/// What each read of the node asks its Backend and its revisions, against state with two records that tell the
/// asked one from the other, so that a read bound to the wrong argument or the wrong source answers the other.
mod bindings {
    use std::num::NonZeroU32;
    use std::path::Path;

    use bytes::Bytes;
    use std::collections::BTreeMap;

    use ostrel_backend::types::{
        CallState, ClaimId, ClaimRequest, DedupSpec, DispatchSpec, NewCall, Registration,
        RevisionNumber, RevisionWrite, Seq, SessionId, SpanId, Target,
    };
    use ostrel_core::call_listing::Page;
    use ostrel_gateway_proto::identifiers::{
        AttemptNumber, Branch, CallId, GroupName, OpId, RegId,
    };
    use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
    use ostrel_gateway_proto::ostrel::gateway::v1::OutcomeCode;
    use ostrel_gateway_proto::ostrel::gateway::v1::TraceContext;
    use ostrel_gateway_proto::ostrel::{Delivery, Dispatch};
    use ostrel_proto::ostrel::internal::v1::policy_snapshot;
    use ostrel_proto::ostrel::internal::v1::{CallRecordInit, PolicySnapshot};
    use ostrel_registry::structural_diff::{ChangeKind, ElementKind};
    use ostrel_values::{NodeId, Ts};

    use super::*;

    const FORWARD: &str = "acme.tokens.v1.Tokens/Forward";
    const CALL_TRACE_ID: &str = "4bf92f3577b34da6a3ce929d0e0e4736";

    fn package() -> ContractPackage {
        "acme.tokens.v1".parse().unwrap()
    }

    fn number(number: u32) -> RevisionNumber {
        RevisionNumber::try_from(number).unwrap()
    }

    fn first_page() -> Page {
        Page {
            after: None,
            limit: NonZeroU32::new(50).unwrap(),
        }
    }

    async fn put(backend: &dyn Backend, root: &str) {
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let compiled = crate::contract::descriptor_set(
            &[manifest.join(root).join("acme/tokens/v1/tokens.proto")],
            &[manifest.join(root), manifest.join("../../proto")],
        )
        .unwrap();
        let canonical =
            ostrel_gateway_proto::canonical_descriptor_set::canonicalize(&compiled).unwrap();
        let seq = backend.contracts(Seq::ZERO).await.unwrap().seq;
        backend
            .put_revision(
                RevisionWrite {
                    package: package(),
                    content_hash: canonical.content_hash().clone(),
                    descriptor_set: Bytes::from(canonical.into_bytes()),
                    pushed_by: root.to_owned(),
                    forced: false,
                    change_summary: String::new(),
                },
                seq,
            )
            .await
            .unwrap();
    }

    /// A Backend that holds two revisions of `acme.tokens.v1`, the second one with a field more, and the node's
    /// latest revisions synced from it.
    async fn two_revisions() -> (&'static dyn Backend, &'static LatestRevisions) {
        let backend: &'static dyn Backend = Box::leak(Box::new(MemoryBackend::new(manual_clock())));
        put(backend, "tests/contracts").await;
        put(backend, "tests/contracts_next").await;
        let latest = contracts_read::empty_latest();
        latest.sync(backend).await.unwrap();
        (backend, latest)
    }

    #[tokio::test]
    async fn the_contracts_read_lists_the_latest_revision_of_what_the_node_holds() {
        let (_backend, latest) = two_revisions().await;

        let listed = contracts_read(latest)(first_page()).await.unwrap();

        let held: Vec<_> = listed
            .items
            .iter()
            .map(|view| (view.package.to_string(), view.revision))
            .collect();
        assert_eq!(held, vec![("acme.tokens.v1".to_owned(), number(2))]);
    }

    #[tokio::test]
    async fn the_contract_read_finds_the_latest_revision_of_the_package_asked_for_and_no_other() {
        let (_backend, latest) = two_revisions().await;

        let found = contract_read(latest)(package()).await.unwrap().unwrap();
        let other = contract_read(latest)("acme.other.v1".parse().unwrap())
            .await
            .unwrap();

        assert_eq!((found.package, found.revision), (package(), number(2)));
        assert!(other.is_none());
    }

    #[tokio::test]
    async fn the_ops_read_lists_the_ops_of_the_latest_revisions_and_the_op_read_finds_one_by_its_id()
     {
        let (backend, latest) = two_revisions().await;

        let listed = ops_read(backend, latest, NodeId::generate())(first_page())
            .await
            .unwrap();
        let found = op_read(backend, latest, NodeId::generate())(FORWARD.parse().unwrap())
            .await
            .unwrap()
            .unwrap();
        let other = op_read(backend, latest, NodeId::generate())(
            "acme.tokens.v1.Tokens/Other".parse().unwrap(),
        )
        .await
        .unwrap();

        let ids: Vec<_> = listed.items.iter().map(|op| op.id.to_string()).collect();
        assert_eq!(ids, vec![FORWARD.to_owned()]);
        assert_eq!(
            (found.id.to_string(), found.revision),
            (FORWARD.to_owned(), number(2))
        );
        assert!(other.is_none());
    }

    #[tokio::test]
    async fn the_diff_read_runs_from_the_older_revision_to_the_newer_the_newer_named_first() {
        let (backend, latest) = two_revisions().await;

        let forward = diff_read(backend, latest)((package(), number(2), number(1)))
            .await
            .unwrap()
            .unwrap();
        let backward = diff_read(backend, latest)((package(), number(1), number(2)))
            .await
            .unwrap()
            .unwrap();

        let changes = |diff: &RevisionDiff| {
            diff.structural
                .changes()
                .iter()
                .map(|change| (change.element, change.name.clone(), change.change))
                .collect::<Vec<_>>()
        };
        let field = "acme.tokens.v1.ForwardRequest.note".to_owned();
        assert_eq!((forward.new, forward.old), (number(2), number(1)));
        assert_eq!(
            changes(&forward),
            vec![(ElementKind::Field, field.clone(), ChangeKind::Added)]
        );
        assert_eq!((backward.new, backward.old), (number(1), number(2)));
        assert_eq!(
            changes(&backward),
            vec![(ElementKind::Field, field, ChangeKind::Removed)]
        );
    }

    fn admitted_call(op: &OpId, label: &str, dedup: Option<(&str, &str)>) -> NewCall {
        let call_id = CallId::generate();
        NewCall {
            call_id,
            op: op.clone(),
            record: CallRecordInit {
                call_id: call_id.to_string(),
                op_id: op.to_string(),
                contract: op.package().to_string(),
                revision: 1,
                content_hash: format!("sha256:{}", "1".repeat(64)),
                exchange_pattern: ExchangePattern::RequestResponse.into(),
                policy: Some(PolicySnapshot {
                    dispatch: Dispatch::Unicast.into(),
                    delivery: Delivery::AtMostOnce.into(),
                    timeout_ms: 30_000,
                    result_retention_ms: 60_000,
                    idempotency: dedup.map(|_| policy_snapshot::Idempotency {
                        source: Some(policy_snapshot::idempotency::Source::KeyHeader(true)),
                        window_ms: 3_600_000,
                        scope: String::new(),
                        max_cached_result_bytes: 1024,
                    }),
                    ..PolicySnapshot::default()
                }),
                tenant: "tenant-a".to_owned(),
                scope: dedup.map_or_else(|| "client-a".to_owned(), |(scope, _)| scope.to_owned()),
                idempotency_key: dedup.map_or_else(String::new, |(_, key)| key.to_owned()),
                client_id: label.to_owned(),
                caller_node: "caller-node".to_owned(),
                trace: Some(TraceContext {
                    traceparent: format!("00-{CALL_TRACE_ID}-00f067aa0ba902b7-01"),
                    ..TraceContext::default()
                }),
                ..CallRecordInit::default()
            },
            forwarded_token: None,
            timeout: Duration::from_secs(2_000_000_000),
            dispatch_grace: Duration::from_secs(10),
            dedup: dedup.map(|(scope, key)| DedupSpec::of(scope, key, [7; 32])),
            quotas: Vec::new(),
            span_id: SpanId::try_from([0, 0, 0, 0, 0, 0, 0, 0xc0]).unwrap(),
        }
    }

    async fn two_calls() -> (&'static dyn Backend, CallId, CallId) {
        let backend: &'static dyn Backend = Box::leak(Box::new(MemoryBackend::new(manual_clock())));
        let op: OpId = FORWARD.parse().unwrap();
        let first = admitted_call(&op, "first-client", Some(("acme", "k1")));
        let second = admitted_call(&op, "second-client", Some(("k1", "acme")));
        let ids = (first.call_id, second.call_id);
        backend.admit(first).await.unwrap();
        backend.admit(second).await.unwrap();
        (backend, ids.0, ids.1)
    }

    /// A call a responder claimed, whose attempt is running.
    async fn running_call() -> (&'static dyn Backend, CallId) {
        let backend: &'static dyn Backend = Box::leak(Box::new(MemoryBackend::new(manual_clock())));
        let op: OpId = FORWARD.parse().unwrap();
        let group: GroupName = "blue".parse().unwrap();
        let registration = Registration {
            reg_id: RegId::generate(),
            client_id: "orders-app".to_owned(),
            session_id: SessionId::try_from("s1").unwrap(),
            node_id: NodeId::generate(),
            group: group.clone(),
            ops: vec![op.clone()],
            capacity: 2,
            labels: BTreeMap::new(),
            lease_ttl: Duration::from_secs(30),
            sdk: None,
        };
        backend.register(registration.clone()).await.unwrap();
        let call = admitted_call(&op, "first-client", None);
        let call_id = call.call_id;
        backend.admit(call).await.unwrap();
        let now = backend.now().await.unwrap();
        backend
            .dispatch(
                &call_id,
                DispatchSpec {
                    prefer: None,
                    target: Target::Group {
                        span_id: SpanId::from_nonzero(std::num::NonZeroU64::MIN),
                        branch: Branch::Unicast,
                        group,
                    },
                    attempt: AttemptNumber::FIRST,
                    queue_expires_at: Ts::try_from(now.unix_micros() + 30_000_000).unwrap(),
                    avoid_session: None,
                    collect: None,
                },
            )
            .await
            .unwrap();
        let claimed = backend
            .claim_invocations(ClaimRequest {
                claim_id: ClaimId::try_from("claim-1").unwrap(),
                reg_id: registration.reg_id,
                session_id: registration.session_id,
                node_id: registration.node_id,
                max: 1,
                lease_ttl: Duration::from_secs(30),
                continuation: None,
            })
            .await
            .unwrap();
        assert_eq!(claimed.invocations.len(), 1, "the attempt is claimed");
        (backend, call_id)
    }

    #[tokio::test]
    async fn the_cancel_write_answers_a_call_whose_attempt_is_stopping_without_an_outcome_and_a_repeat_as_not_made()
     {
        let (backend, call_id) = running_call().await;
        let write = cancel_write(backend);

        let stopping = write((call_id, "control:olga".to_owned(), reason()))
            .await
            .unwrap()
            .unwrap();
        let again = write((call_id, "control:olga".to_owned(), reason()))
            .await
            .unwrap()
            .unwrap();

        assert_eq!(
            stopping,
            CancelAnswer {
                call_id,
                outcome: None,
                made: true,
                trace_id: CALL_TRACE_ID.to_owned(),
                span_id: backend
                    .call(&call_id)
                    .await
                    .unwrap()
                    .unwrap()
                    .span_id
                    .to_string(),
            }
        );
        assert_eq!(
            again,
            CancelAnswer {
                call_id,
                outcome: None,
                made: false,
                trace_id: String::new(),
                span_id: String::new(),
            }
        );
    }

    #[tokio::test]
    async fn the_removal_write_names_the_registration_it_removed_field_by_field_and_none_for_one_nobody_holds()
     {
        let backend: &'static dyn Backend = Box::leak(Box::new(MemoryBackend::new(manual_clock())));
        let reg_id = RegId::generate();
        backend
            .register(Registration {
                reg_id,
                client_id: "orders-app".to_owned(),
                session_id: SessionId::try_from("s1").unwrap(),
                node_id: NodeId::generate(),
                group: "blue".parse().unwrap(),
                ops: vec![
                    FORWARD.parse().unwrap(),
                    "acme.tokens.v1.Tokens/Other".parse().unwrap(),
                ],
                capacity: 2,
                labels: BTreeMap::new(),
                lease_ttl: Duration::from_secs(30),
                sdk: None,
            })
            .await
            .unwrap();
        let write = remove_registration_write(backend);

        let unknown = write(RegId::generate()).await;
        let removed = write(reg_id).await;
        let again = write(reg_id).await;

        assert_eq!(unknown, Ok(None));
        assert_eq!(
            removed,
            Ok(Some(RemovedRegistration {
                reg_id,
                client_id: "orders-app".to_owned(),
                group: "blue".to_owned(),
                ops: vec![FORWARD.to_owned(), "acme.tokens.v1.Tokens/Other".to_owned()],
            }))
        );
        assert_eq!(again, Ok(None));
    }

    #[tokio::test]
    async fn the_call_read_finds_the_call_asked_for_and_not_the_other() {
        let (backend, first, second) = two_calls().await;

        let found = call_read(backend)(second).await.unwrap().unwrap();
        let other = call_read(backend)(first).await.unwrap().unwrap();
        let unknown = call_read(backend)(CallId::generate()).await.unwrap();

        assert_eq!(found.init.client_id, "second-client");
        assert_eq!(other.init.client_id, "first-client");
        assert!(unknown.is_none());
    }

    fn reason() -> CancelReason {
        CancelReason::try_from("the contract is being replaced".to_owned()).unwrap()
    }

    #[tokio::test]
    async fn the_cancel_write_answers_a_call_it_ended_as_made_and_the_same_cancel_again_as_not_made()
     {
        let (backend, first, second) = two_calls().await;
        let write = cancel_write(backend);

        let ended = write((first, "control:olga".to_owned(), reason()))
            .await
            .unwrap()
            .unwrap();
        let again = write((first, "control:olga".to_owned(), reason()))
            .await
            .unwrap()
            .unwrap();
        let untouched = backend.call(&second).await.unwrap().unwrap();

        assert_eq!(ended.call_id, first);
        assert_eq!(
            ended.outcome.as_ref().map(|outcome| outcome.code),
            Some(OutcomeCode::Cancelled.into())
        );
        assert!(ended.made);
        assert_eq!(again.outcome, ended.outcome);
        assert!(!again.made);
        assert_eq!(untouched.state, CallState::Admitted);
        assert!(untouched.cancel.is_none());
    }

    #[tokio::test]
    async fn the_bulk_write_cancels_the_calls_of_the_filter_and_no_other_and_counts_them_into_the_progress()
     {
        let (backend, _first, _second) = two_calls().await;
        let other_op: OpId = "acme.tokens.v1.Tokens/Other".parse().unwrap();
        backend
            .admit(admitted_call(&other_op, "third-client", None))
            .await
            .unwrap();
        let write = cancel_matching_write(backend);
        let progress = BulkProgress::default();
        let filter = CallFilter {
            op: Some(FORWARD.parse().unwrap()),
            ..CallFilter::default()
        };

        let done = write((
            filter,
            "control:olga".to_owned(),
            reason(),
            progress.clone(),
        ))
        .await
        .unwrap();

        assert_eq!(
            done,
            BulkCancelled {
                cancelled: 2,
                more: false,
                failure: None,
            }
        );
        assert_eq!(
            progress.counter().load(std::sync::atomic::Ordering::SeqCst),
            2
        );
    }

    #[tokio::test]
    async fn the_dedup_read_looks_a_record_up_by_op_then_scope_then_key() {
        let (backend, first, second) = two_calls().await;
        let op: OpId = FORWARD.parse().unwrap();

        let by_first = dedup_read(backend)((op.clone(), "acme".to_owned(), "k1".to_owned()))
            .await
            .unwrap()
            .unwrap();
        let by_second = dedup_read(backend)((op, "k1".to_owned(), "acme".to_owned()))
            .await
            .unwrap()
            .unwrap();

        assert_eq!(by_first.call_id, first);
        assert_eq!(by_second.call_id, second);
    }
}

mod login_discovery_of_the_config {
    use ostrel_control::admin_api::LoginDiscovery;

    use super::*;

    fn config_with(cli: &str) -> ClusterConfig {
        ClusterConfig::from_yaml(&format!(
            "{CONFIG}auth:\n  control:\n    issuers:\n      - name: corp\n        issuer: https://login.acme.com\n        audiences: [ostrel-control]\n{cli}"
        ))
        .expect("the fixture's config parses")
    }

    #[test]
    fn the_cli_names_an_issuer_whose_url_the_discovery_gives() {
        let config = config_with("    cli:\n      issuer: corp\n      client_id: ostrel-cli\n");

        assert_eq!(
            login_discovery(&config.auth),
            Some(LoginDiscovery {
                issuer: "https://login.acme.com".to_owned(),
                client_id: "ostrel-cli".to_owned(),
                scopes: vec!["openid".to_owned()],
                audience: None,
            })
        );
    }

    #[test]
    fn the_audience_of_the_cli_is_the_audience_the_discovery_gives() {
        let config = config_with(
            "    cli:\n      issuer: corp\n      client_id: ostrel-cli\n      audience: https://ostrel.acme.example/api\n",
        );

        assert_eq!(
            login_discovery(&config.auth).and_then(|discovery| discovery.audience),
            Some("https://ostrel.acme.example/api".to_owned())
        );
    }

    #[test]
    fn the_scopes_of_the_cli_are_the_scopes_the_discovery_gives() {
        let config = config_with(
            "    cli:\n      issuer: corp\n      client_id: ostrel-cli\n      scopes: [openid, offline_access]\n",
        );

        assert_eq!(
            login_discovery(&config.auth).map(|discovery| discovery.scopes),
            Some(vec!["openid".to_owned(), "offline_access".to_owned()])
        );
    }

    #[test]
    fn a_config_without_a_cli_gives_no_discovery() {
        assert_eq!(login_discovery(&config_with("").auth), None);
    }
}
