use std::collections::BTreeMap;
use std::num::NonZeroU64;
use std::time::Duration;

use bytes::Bytes;
use ostrel_backend::types::{
    AttemptProgress, CallFilter, CallState, ExpiryKind, ExpirySubject, GroupInfo, LeaseState,
    RegRenewal, ReportId, StateFilter,
};
use ostrel_backend::{Backend, Clock, ManualClock};
use ostrel_config::{CapsConfig, RespondersConfig};
use ostrel_gateway_proto::identifiers::{AttemptNumber, Branch, CallId};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    ExchangePattern, Executed, OutcomeCode, Progress, RejectReason, TraceContext,
};
use ostrel_values::NodeId;

use super::*;
use crate::responders::credits::{Granted, UnknownRegistration};
use crate::responders::registration::RegistrationRequest;
use crate::responders::result::ReportedResult;
use crate::responders::settings::InstanceLabelsError;
use crate::test_backend::{FailingMethod, FakeBackend, FakeCall};
use crate::test_support::{
    CallSettings, LOCAL_START_MICROS, SERVED_CONTRACT, SteppedClock, access_token, asking_node,
    authz_defaults, authz_defaults_serving_every_client, backend_clock, cel_compiler, client_auth,
    config, local_clock, new_call, op, orders_revision, synced_revisions, system_time,
};

/// How many times a test lets the other tasks run while it waits for a listing: a bound after which the
/// assertion that follows fails with what was listed, where an unbounded loop would hang.
const YIELDS_BEFORE_GIVING_UP: u32 = 10_000;

const CREATE: &str = "acme.orders.v1.Orders/Create";
const LOOKUP: &str = "acme.orders.v1.Orders/Lookup";
const ORDER: &str = "acme.orders.v1.Order";
const LEASE_TTL: Duration = Duration::from_secs(30);
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(10);

/// A node a responder opened a Session with.
pub(super) struct Fixture {
    pub(super) backend: FakeBackend,
    latest: Arc<LatestRevisions>,
    clock: NodeClock,
    node_id: NodeId,
    instance: ResponderInstance,
    wakes: Arc<QueueWakes>,
}

pub(super) async fn fixture() -> Fixture {
    fixture_on(backend_clock()).await
}

async fn fixture_on(backend_time: Arc<ManualClock>) -> Fixture {
    fixture_reading(backend_time, local_clock()).await
}

/// A node whose local clock is `local`, which a test moves.
pub(super) async fn fixture_reading(
    backend_time: Arc<ManualClock>,
    local: Arc<dyn Clock>,
) -> Fixture {
    let backend = FakeBackend::new(backend_time);
    backend.store_revision(orders_revision(SERVED_CONTRACT, 1));
    let latest = synced_revisions(&backend).await;
    let clock = NodeClock::sync(local, &backend)
        .await
        .expect("the fake Backend answers its time");
    backend.take_calls();
    let wakes = Arc::new(QueueWakes::new(clock.local_shared()));
    Fixture {
        backend,
        latest,
        clock,
        node_id: NodeId::generate(),
        instance: instance("session-1", "orders-app"),
        wakes,
    }
}

fn instance(session: &str, client_id: &str) -> ResponderInstance {
    ResponderInstance::new(
        SessionId::try_from(session).expect("the test session id is not empty"),
        authenticated(client_id),
    )
}

/// The Client a responder's `Hello` authenticated as.
fn authenticated(client_id: &str) -> SessionToken {
    let at = system_time(Ts::try_from(LOCAL_START_MICROS).expect("the test instant is valid"));
    let auth = client_auth();
    let token = access_token(client_id, at);
    SessionToken::new(
        &auth
            .validate_access_token(&token, at)
            .expect("the test token is valid"),
    )
}

fn responders() -> RespondersConfig {
    RespondersConfig {
        lease_ttl: ostrel_config::ConfigDuration::from_secs(30),
        heartbeat_interval: ostrel_config::ConfigDuration::from_secs(10),
        max_registrations_per_session: 4,
    }
}

fn caps() -> CapsConfig {
    CapsConfig {
        max_capacity_per_session: 16,
        ..config().caps
    }
}

pub(super) fn sessions<'a>(
    fixture: &'a Fixture,
    cel: &'a CelCompiler,
    defaults: &'a AuthzDefaultRules,
) -> ResponderSessions<'a> {
    let cluster = config();
    ResponderSessions::new(
        &fixture.backend,
        &fixture.latest,
        Arc::new(ClusterPolicy::from_config(&cluster).expect("the test cluster policy is valid")),
        &fixture.clock,
        cel,
        defaults,
        &responders(),
        &caps(),
        fixture.node_id,
    )
    .waking_queues_by(Arc::clone(&fixture.wakes))
}

/// Like `with_sessions!`, for a node that seals the protected fields of its calls by `seal`.
macro_rules! with_sessions_sealing {
    ($fixture:expr, $seal:expr, |$sessions:ident| $body:block) => {{
        let cel = $crate::test_support::cel_compiler();
        let defaults = $crate::test_support::authz_defaults();
        let $sessions =
            $crate::responders::mod_test::sessions($fixture, &cel, &defaults).sealing_by($seal);
        $body
    }};
}
pub(super) use with_sessions_sealing;

/// Runs `body` with the node's responder use cases, which borrow the compiled rules.
macro_rules! with_sessions {
    ($fixture:expr, |$sessions:ident| $body:block) => {{
        let cel = cel_compiler();
        let defaults = authz_defaults();
        let $sessions = sessions($fixture, &cel, &defaults);
        $body
    }};
}

/// Like `with_sessions!`, for a cluster whose every client may serve.
macro_rules! with_sessions_any_client_serves {
    ($fixture:expr, |$sessions:ident| $body:block) => {{
        let cel = cel_compiler();
        let defaults = authz_defaults_serving_every_client();
        let $sessions = sessions($fixture, &cel, &defaults);
        $body
    }};
}

fn request(ops: &[&str]) -> RegistrationRequest {
    let revision = orders_revision(SERVED_CONTRACT, 1);
    RegistrationRequest {
        reg_id: None,
        group: "eu".to_owned(),
        ops: ops.iter().map(|op| (*op).to_owned()).collect(),
        capacity: 4,
        descriptor_set: revision.descriptor_set.to_vec(),
        descriptor_hash: revision.meta.content_hash.to_string(),
        labels: BTreeMap::new(),
    }
}

fn backend_now(fixture: &Fixture) -> Ts {
    fixture
        .clock
        .backend_now()
        .expect("the test clock stays in range")
}

fn lease_end(fixture: &Fixture) -> Ts {
    Ts::try_from(backend_now(fixture).unix_micros() + 30_000_000).expect("the lease end is valid")
}

/// A claimed invocation whose deadlines are the given instants, which only `time_left` reads.
fn claimed_ending(deadline: Ts, attempt_deadline: Option<Ts>) -> Invocation {
    Invocation {
        forwarded_token: None,
        attempt_ref: AttemptRef {
            call_id: CallId::generate(),
            branch: Branch::Unicast,
            attempt: AttemptNumber::FIRST,
        },
        op: CREATE.parse().expect("the test op id is valid"),
        revision: revision_number(1),
        attempt_span_id: SpanId::from_nonzero(NonZeroU64::MIN),
        encrypt_payloads: false,
        exchange_pattern: ExchangePattern::RequestResponse,
        deadline,
        idempotency_key: None,
        payload: Bytes::new(),
        metadata: Bytes::new(),
        forward: Bytes::new(),
        trace: TraceContext::default(),
        lease_expires_at: deadline,
        tenant: String::new(),
        declared_errors: Vec::new(),
        progress_interval: None,
        attempt_deadline,
    }
}

fn after(now: Ts, by: Duration) -> Ts {
    Ts::try_from(now.unix_micros() + i64::try_from(by.as_micros()).expect("a test span"))
        .expect("the test instant is valid")
}

#[tokio::test]
async fn the_time_left_of_a_claimed_invocation_is_counted_from_the_nodes_backend_time() {
    let fixture = fixture().await;
    let now = backend_now(&fixture);

    let (calls_deadline, attempts_own, calls_own_is_nearer) =
        with_sessions!(&fixture, |sessions| {
            (
                sessions.time_left(&claimed_ending(after(now, Duration::from_secs(30)), None)),
                sessions.time_left(&claimed_ending(
                    after(now, Duration::from_secs(30)),
                    Some(after(now, Duration::from_secs(7))),
                )),
                sessions.time_left(&claimed_ending(
                    after(now, Duration::from_secs(4)),
                    Some(after(now, Duration::from_secs(7))),
                )),
            )
        });

    assert_eq!(
        (calls_deadline, attempts_own, calls_own_is_nearer),
        (
            Some(Duration::from_secs(30)),
            Some(Duration::from_secs(7)),
            Some(Duration::from_secs(4))
        )
    );
}

#[tokio::test]
async fn the_time_left_shrinks_by_what_the_nodes_clock_has_passed_and_is_zero_once_the_instant_came()
 {
    let local = local_clock();
    let fixture = fixture_reading(backend_clock(), Arc::<ManualClock>::clone(&local)).await;
    let deadline = after(backend_now(&fixture), Duration::from_secs(10));
    let claimed = claimed_ending(deadline, None);

    let before = with_sessions!(&fixture, |sessions| { sessions.time_left(&claimed) });
    local
        .advance(Duration::from_secs(4))
        .expect("the test clock stays in range");
    let later = with_sessions!(&fixture, |sessions| { sessions.time_left(&claimed) });
    local
        .advance(Duration::from_secs(6))
        .expect("the test clock stays in range");
    let at_the_instant = with_sessions!(&fixture, |sessions| { sessions.time_left(&claimed) });
    local
        .advance(Duration::from_secs(1))
        .expect("the test clock stays in range");
    let past_it = with_sessions!(&fixture, |sessions| { sessions.time_left(&claimed) });

    assert_eq!(
        (before, later, at_the_instant, past_it),
        (
            Some(Duration::from_secs(10)),
            Some(Duration::from_secs(6)),
            Some(Duration::ZERO),
            Some(Duration::ZERO)
        )
    );
}

#[tokio::test]
async fn a_node_that_cannot_read_backend_time_tells_no_time_left() {
    let mut fixture = fixture().await;
    let local = Arc::new(ManualClock::new(Ts::UNIX_EPOCH));
    let far_ahead = FakeBackend::new(Arc::new(ManualClock::new(
        Ts::try_from(i64::MAX - 1).expect("the largest test instant is valid"),
    )));
    fixture.clock = NodeClock::sync(Arc::clone(&local) as Arc<dyn Clock>, &far_ahead)
        .await
        .expect("the fake Backend answers its time");
    local
        .advance(Duration::from_micros(2))
        .expect("the test clock stays in range");
    let claimed = claimed_ending(Ts::UNIX_EPOCH, None);

    let left = with_sessions!(&fixture, |sessions| { sessions.time_left(&claimed) });

    assert_eq!(left, None);
}

fn labelled(ops: &[&str], labels: &[(&str, &str)]) -> RegistrationRequest {
    RegistrationRequest {
        labels: labels
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect(),
        ..request(ops)
    }
}

fn many_labels(count: usize) -> Vec<(String, String)> {
    (0..count)
        .map(|index| (format!("label-{index:02}"), "v".to_owned()))
        .collect()
}

fn labelled_with(ops: &[&str], labels: Vec<(String, String)>) -> RegistrationRequest {
    RegistrationRequest {
        labels: labels.into_iter().collect(),
        ..request(ops)
    }
}

fn stored_labels(fixture: &Fixture, registered: &Registered) -> BTreeMap<String, String> {
    fixture
        .backend
        .registration(&registered.reg_id)
        .expect("the Backend holds the registration")
        .0
        .labels
}

#[tokio::test]
async fn a_registration_that_declares_no_labels_has_none() {
    let fixture = fixture().await;
    let mut held = SessionRegistrations::default();

    let unlabelled = with_sessions!(&fixture, |sessions| {
        sessions
            .register(&fixture.instance, &mut held, request(&[CREATE]))
            .await
            .expect("the registration is accepted")
    });

    assert_eq!(stored_labels(&fixture, &unlabelled), BTreeMap::new());
}

#[tokio::test]
async fn a_registration_that_declares_labels_has_those_and_one_that_declares_none_has_none() {
    let fixture = fixture().await;
    let mut held = SessionRegistrations::default();

    let (own, none) = with_sessions!(&fixture, |sessions| {
        let own = sessions
            .register(
                &fixture.instance,
                &mut held,
                labelled(&[CREATE], &[("tier", "hot")]),
            )
            .await
            .expect("the registration is accepted");
        let none = sessions
            .register(&fixture.instance, &mut held, labelled(&[LOOKUP], &[]))
            .await
            .expect("the registration is accepted");
        (own, none)
    });

    assert_eq!(
        (
            stored_labels(&fixture, &own),
            stored_labels(&fixture, &none)
        ),
        (
            BTreeMap::from([("tier".to_owned(), "hot".to_owned())]),
            BTreeMap::new()
        )
    );
}

#[tokio::test]
async fn two_registrations_of_one_session_declare_one_label_key_with_two_values_and_each_keeps_its_own()
 {
    let fixture = fixture().await;
    let mut held = SessionRegistrations::default();

    let (first, second) = with_sessions!(&fixture, |sessions| {
        let first = sessions
            .register(
                &fixture.instance,
                &mut held,
                labelled(&[CREATE], &[("color", "red")]),
            )
            .await
            .expect("the first registration is accepted");
        let second = sessions
            .register(
                &fixture.instance,
                &mut held,
                labelled(&[LOOKUP], &[("color", "blue")]),
            )
            .await
            .expect("the second registration is accepted");
        (first, second)
    });

    assert_eq!(
        (
            stored_labels(&fixture, &first),
            stored_labels(&fixture, &second)
        ),
        (
            BTreeMap::from([("color".to_owned(), "red".to_owned())]),
            BTreeMap::from([("color".to_owned(), "blue".to_owned())]),
        )
    );
    assert_eq!(held.count(), 2);
}

#[tokio::test]
async fn a_registration_may_carry_as_many_labels_as_an_instance_may() {
    let fixture = fixture().await;
    let mut held = SessionRegistrations::default();
    let at_the_bound = many_labels(16);

    let registered = with_sessions!(&fixture, |sessions| {
        sessions
            .register(
                &fixture.instance,
                &mut held,
                labelled_with(&[CREATE], at_the_bound),
            )
            .await
            .expect("sixteen labels are within the bound")
    });

    assert_eq!(stored_labels(&fixture, &registered).len(), 16);
}

#[tokio::test]
async fn a_registration_that_declares_more_labels_than_an_instance_may_carry_is_refused_and_the_other_is_not_affected()
 {
    let fixture = fixture().await;
    let mut held = SessionRegistrations::default();

    let (refused, other) = with_sessions!(&fixture, |sessions| {
        let refused = sessions
            .register(
                &fixture.instance,
                &mut held,
                labelled_with(&[CREATE], many_labels(17)),
            )
            .await
            .expect_err("seventeen labels");
        fixture.backend.take_calls();
        let other = sessions
            .register(
                &fixture.instance,
                &mut held,
                labelled(&[LOOKUP], &[("color", "blue")]),
            )
            .await
            .expect("the other registration is accepted");
        (refused, other)
    });

    assert!(
        matches!(
            &refused,
            RegisterError::Refused(RegisterRefused::Labels(InstanceLabelsError::TooMany {
                count: 17,
                max: 16
            }))
        ),
        "{refused:?}"
    );
    assert_eq!(held.count(), 1);
    assert_eq!(
        stored_labels(&fixture, &other),
        BTreeMap::from([("color".to_owned(), "blue".to_owned())])
    );
}

#[tokio::test]
async fn a_registration_whose_label_has_no_name_or_is_too_long_is_refused_with_that_error_and_writes_nothing()
 {
    let fixture = fixture().await;
    let mut held = SessionRegistrations::default();
    fixture.backend.take_calls();

    let (nameless, long) = with_sessions!(&fixture, |sessions| {
        let nameless = sessions
            .register(
                &fixture.instance,
                &mut held,
                labelled(&[CREATE], &[("", "x")]),
            )
            .await
            .expect_err("a label has a name");
        let value = "v".repeat(253);
        let long = sessions
            .register(
                &fixture.instance,
                &mut held,
                labelled(&[CREATE], &[("long", value.as_str())]),
            )
            .await
            .expect_err("the label is 257 bytes");
        (nameless, long)
    });

    assert!(
        matches!(
            &nameless,
            RegisterError::Refused(RegisterRefused::Labels(InstanceLabelsError::EmptyName))
        ),
        "{nameless:?}"
    );
    assert!(
        matches!(
            &long,
            RegisterError::Refused(RegisterRefused::Labels(InstanceLabelsError::LabelTooLong {
                name,
                bytes: 257,
                max: 256,
            })) if name == "long"
        ),
        "{long:?}"
    );
    assert_eq!(fixture.backend.take_calls(), Vec::new());
    assert_eq!(held.count(), 0);
}

#[tokio::test]
async fn a_label_of_exactly_the_longest_length_is_accepted() {
    let fixture = fixture().await;
    let mut held = SessionRegistrations::default();
    let value = "v".repeat(252);

    let registered = with_sessions!(&fixture, |sessions| {
        sessions
            .register(
                &fixture.instance,
                &mut held,
                labelled(&[CREATE], &[("long", value.as_str())]),
            )
            .await
            .expect("the label is 256 bytes")
    });

    assert_eq!(
        stored_labels(&fixture, &registered).get("long"),
        Some(&value)
    );
}

#[test]
fn a_refused_label_is_told_to_the_responder_as_an_invalid_argument_naming_what_broke_the_bound() {
    let refused = RegisterRefused::Labels(InstanceLabelsError::TooMany { count: 17, max: 16 });

    assert_eq!(refused.reason(), RejectReason::InvalidArgument);
    assert_eq!(
        refused.violations(),
        vec!["a responder instance carries 17 labels, more than the 16 allowed".to_owned()]
    );
}

#[tokio::test]
async fn a_resume_re_binds_each_registration_with_its_own_labels_and_refuses_only_the_one_that_breaks_a_bound()
 {
    let fixture = fixture().await;
    let mut held = SessionRegistrations::default();

    let resumed = with_sessions!(&fixture, |sessions| {
        sessions
            .resume(
                &fixture.instance,
                &mut held,
                ResumeRequest {
                    registrations: vec![
                        labelled_with(&[CREATE], many_labels(17)),
                        labelled(&[LOOKUP], &[("color", "blue")]),
                    ],
                    in_flight: Vec::new(),
                },
            )
            .await
            .expect("a refused registration does not fail the resume")
    });

    assert_eq!(resumed.registrations.len(), 2);
    assert_eq!(
        resumed.registrations[0],
        Err(RegisterRefused::Labels(InstanceLabelsError::TooMany {
            count: 17,
            max: 16
        }))
    );
    let kept = resumed.registrations[1]
        .as_ref()
        .expect("the second registration is re-bound");
    assert_eq!(
        stored_labels(&fixture, kept),
        BTreeMap::from([("color".to_owned(), "blue".to_owned())])
    );
}

#[tokio::test]
async fn the_node_tells_a_responder_the_leases_and_cadence_it_configured() {
    let fixture = fixture().await;

    let terms = with_sessions!(&fixture, |sessions| { sessions.terms() });

    assert_eq!(
        terms,
        SessionTerms {
            lease_ttl: LEASE_TTL,
            heartbeat_interval: HEARTBEAT_INTERVAL,
        }
    );
}

#[tokio::test]
async fn a_registration_reaches_the_backend_bound_to_the_session_and_its_node() {
    let fixture = fixture().await;
    let mut held = SessionRegistrations::default();

    let registered = with_sessions!(&fixture, |sessions| {
        sessions
            .register(&fixture.instance, &mut held, request(&[CREATE, LOOKUP]))
            .await
            .expect("the registration is accepted")
    });

    assert_eq!(registered.ops, vec![op(CREATE), op(LOOKUP)]);
    assert_eq!(registered.capacity.get(), 4);
    assert_eq!(registered.lease_expires_at, lease_end(&fixture));
    let (stored, credits, expires_at) = fixture
        .backend
        .registration(&registered.reg_id)
        .expect("the Backend holds the registration");
    assert_eq!(stored.session_id, fixture.instance.session_id);
    assert_eq!(stored.node_id, fixture.node_id);
    assert_eq!(stored.group, "eu".parse().unwrap());
    assert_eq!(stored.ops, vec![op(CREATE), op(LOOKUP)]);
    assert_eq!(stored.capacity, 4);
    assert_eq!(stored.labels, BTreeMap::new());
    assert_eq!(stored.lease_ttl, LEASE_TTL);
    assert_eq!(credits, 4, "a new registration advertises its capacity");
    assert_eq!(expires_at, registered.lease_expires_at);
}

#[tokio::test]
async fn a_registration_reaches_the_backend_with_the_sdk_its_session_declared() {
    let fixture = fixture().await;
    let declaring = fixture
        .instance
        .clone()
        .declaring(Some("ostrel-rust/1.4.2".to_owned()));
    let mut held = SessionRegistrations::default();

    let registered = with_sessions!(&fixture, |sessions| {
        sessions
            .register(&declaring, &mut held, request(&[CREATE]))
            .await
            .expect("the registration is accepted")
    });

    let (stored, _credits, _expires_at) = fixture
        .backend
        .registration(&registered.reg_id)
        .expect("the Backend holds the registration");
    assert_eq!(stored.sdk, Some("ostrel-rust/1.4.2".to_owned()));
}

#[tokio::test]
async fn a_registration_of_a_session_that_declared_no_sdk_reaches_the_backend_without_one() {
    let fixture = fixture().await;
    let mut held = SessionRegistrations::default();

    let registered = with_sessions!(&fixture, |sessions| {
        sessions
            .register(&fixture.instance, &mut held, request(&[CREATE]))
            .await
            .expect("the registration is accepted")
    });

    let (stored, _credits, _expires_at) = fixture
        .backend
        .registration(&registered.reg_id)
        .expect("the Backend holds the registration");
    assert_eq!(stored.sdk, None);
}

#[tokio::test]
async fn a_registration_looks_for_the_calls_waiting_for_each_of_its_ops_once_the_backend_holds_it()
{
    let fixture = fixture().await;
    let mut held = SessionRegistrations::default();
    fixture.backend.take_calls();

    with_sessions!(&fixture, |sessions| {
        let (requests, mut queue) = wake_channel();
        let sessions = sessions.waking_waiting_calls(&config().housekeeping, requests);
        sessions
            .register(&fixture.instance, &mut held, request(&[CREATE, LOOKUP]))
            .await
            .expect("the registration is accepted");
        assert_eq!(sessions.serve_queued_wakes(&mut queue).await, 1);
    });

    let waiting = |op: &str| {
        FakeCall::Calls(CallFilter {
            op: Some(op.parse().expect("the test op is valid")),
            state: Some(StateFilter::Is(CallState::Waiting)),
            ..CallFilter::default()
        })
    };
    let calls = fixture.backend.take_calls();
    let registered = calls
        .iter()
        .position(|call| matches!(call, FakeCall::Register(_)))
        .expect("the registration reaches the Backend");
    assert_eq!(
        calls[registered + 1..]
            .iter()
            .filter(|call| matches!(call, FakeCall::Calls(_)))
            .cloned()
            .collect::<Vec<_>>(),
        vec![waiting(CREATE), waiting(LOOKUP)]
    );
}

fn listings(fixture: &Fixture) -> Vec<CallFilter> {
    fixture
        .backend
        .take_calls()
        .into_iter()
        .filter_map(|call| {
            if let FakeCall::Calls(filter) = call {
                Some(filter)
            } else {
                None
            }
        })
        .collect()
}

fn waiting_for(op: &str) -> CallFilter {
    CallFilter {
        op: Some(op.parse().expect("the test op is valid")),
        state: Some(StateFilter::Is(CallState::Waiting)),
        ..CallFilter::default()
    }
}

#[tokio::test]
async fn a_registration_is_answered_before_the_calls_waiting_for_its_ops_are_looked_for() {
    let fixture = fixture().await;
    let mut held = SessionRegistrations::default();
    fixture.backend.take_calls();

    with_sessions!(&fixture, |sessions| {
        let (requests, mut queue) = wake_channel();
        let sessions = sessions.waking_waiting_calls(&config().housekeeping, requests);

        sessions
            .register(&fixture.instance, &mut held, request(&[CREATE, LOOKUP]))
            .await
            .expect("the registration is accepted");

        assert_eq!(
            listings(&fixture),
            Vec::new(),
            "the registration looked for no waiting call"
        );
        assert_eq!(sessions.serve_queued_wakes(&mut queue).await, 1);
        assert_eq!(
            listings(&fixture),
            vec![waiting_for(CREATE), waiting_for(LOOKUP)],
            "the loop that serves the request looks for the calls of each op, in order"
        );
    });
}

#[tokio::test]
async fn a_registration_is_answered_and_a_heartbeat_served_while_a_wake_is_held_open() {
    let fixture = fixture().await;
    let mut held = SessionRegistrations::default();
    fixture.backend.take_calls();
    fixture.backend.hold_calls();

    with_sessions!(&fixture, |sessions| {
        let (requests, mut queue) = wake_channel();
        let sessions = sessions.waking_waiting_calls(&config().housekeeping, requests);
        let first = sessions
            .register(&fixture.instance, &mut held, request(&[CREATE]))
            .await
            .expect("the registration is accepted");
        held.grant_more(&first.reg_id, 3)
            .expect("the Session holds it");
        let mut wake = std::pin::pin!(sessions.serve_queued_wakes(&mut queue));
        let mut listed = Vec::new();
        for _ in 0..YIELDS_BEFORE_GIVING_UP {
            if !listed.is_empty() {
                break;
            }
            tokio::select! {
                biased;
                served = &mut wake => panic!("the wake served {served} while its listing is held"),
                () = tokio::task::yield_now() => listed = listings(&fixture),
            }
        }
        assert_eq!(
            listed,
            vec![waiting_for(CREATE)],
            "the wake is held at its listing"
        );

        let second = sessions
            .register(&fixture.instance, &mut held, request(&[LOOKUP]))
            .await
            .expect("a second registration is accepted while the wake is held");
        let leases = sessions
            .renew(&fixture.instance, &mut held)
            .await
            .expect("the heartbeat is served while the wake is held");

        assert_eq!(second.ops, vec![op(LOOKUP)]);
        assert_eq!(
            leases,
            vec![
                (
                    first.reg_id,
                    LeaseState::Ok {
                        expires_at: lease_end(&fixture)
                    }
                ),
                (
                    second.reg_id,
                    LeaseState::Ok {
                        expires_at: lease_end(&fixture)
                    }
                ),
            ]
        );
        fixture.backend.release_calls();
        assert_eq!(
            wake.await,
            2,
            "both requests are served once it is released"
        );
    });
}

#[tokio::test]
async fn a_wake_goes_on_to_the_next_op_when_the_listing_of_one_fails() {
    let fixture = fixture().await;
    let mut held = SessionRegistrations::default();
    fixture.backend.take_calls();

    with_sessions!(&fixture, |sessions| {
        let (requests, mut queue) = wake_channel();
        let sessions = sessions.waking_waiting_calls(&config().housekeeping, requests);
        sessions
            .register(&fixture.instance, &mut held, request(&[CREATE, LOOKUP]))
            .await
            .expect("the registration is accepted");
        fixture.backend.fail(FailingMethod::Calls, 1);
        fixture.backend.take_calls();

        assert_eq!(sessions.serve_queued_wakes(&mut queue).await, 1);

        assert_eq!(
            listings(&fixture),
            vec![waiting_for(CREATE), waiting_for(LOOKUP)],
            "the failed listing of the first op does not stop the second's"
        );
    });
}

#[tokio::test]
async fn a_registration_dispatches_the_call_waiting_for_its_op() {
    let fixture = fixture().await;
    let mut held = SessionRegistrations::default();
    let call = new_call(CallSettings::default(), backend_now(&fixture));
    fixture
        .backend
        .admit(call.clone())
        .await
        .expect("the call is admitted");
    fixture
        .backend
        .wait_one(&call.call_id, call.deadline, None)
        .await
        .expect("the call waits");

    with_sessions!(&fixture, |sessions| {
        let (requests, mut queue) = wake_channel();
        let sessions = sessions.waking_waiting_calls(&config().housekeeping, requests);
        sessions
            .register(&fixture.instance, &mut held, request(&[CREATE]))
            .await
            .expect("the registration is accepted");
        assert_eq!(sessions.serve_queued_wakes(&mut queue).await, 1);
    });

    assert_eq!(
        fixture.backend.state_of(&call.call_id),
        Some(CallState::Queued),
        "the registration of a responder for its op queued the waiting call"
    );
}

#[tokio::test]
async fn the_attempt_a_registration_dispatches_for_a_waiting_call_carries_the_span_id_the_sessions_draw()
 {
    let fixture = fixture().await;
    let mut held = SessionRegistrations::default();
    let call = new_call(CallSettings::default(), backend_now(&fixture));
    fixture
        .backend
        .admit(call.clone())
        .await
        .expect("the call is admitted");
    fixture
        .backend
        .wait_one(&call.call_id, call.deadline, None)
        .await
        .expect("the call waits");
    fixture.backend.take_calls();

    with_sessions!(&fixture, |sessions| {
        let draw = SpanIdDraw {
            below: &|_bound| 41,
        };
        let sessions = sessions.drawing_span_ids_by(draw);
        let (requests, mut queue) = wake_channel();
        let sessions = sessions.waking_waiting_calls(&config().housekeeping, requests);
        sessions
            .register(&fixture.instance, &mut held, request(&[CREATE]))
            .await
            .expect("the registration is accepted");
        assert_eq!(sessions.serve_queued_wakes(&mut queue).await, 1);
    });

    let sent: Vec<_> = fixture
        .backend
        .take_calls()
        .into_iter()
        .filter_map(|call| {
            if let FakeCall::Dispatch { spec, .. } = call {
                Some(spec.target)
            } else {
                None
            }
        })
        .collect();
    let drawn = SpanId::from_nonzero(NonZeroU64::new(42).expect("forty-two is not zero"));
    let ids: Vec<_> = sent
        .iter()
        .map(|target| match target {
            ostrel_backend::types::Target::Group { span_id, .. }
            | ostrel_backend::types::Target::Unassigned { span_id, .. } => Some(*span_id),
            ostrel_backend::types::Target::Broadcast { .. } => None,
        })
        .collect();
    assert_eq!(ids, vec![Some(drawn)], "{sent:?}");
}

#[tokio::test]
async fn a_registration_the_session_holds_starts_with_no_credits() {
    let fixture = fixture().await;
    let mut held = SessionRegistrations::default();

    let registered = with_sessions!(&fixture, |sessions| {
        sessions
            .register(&fixture.instance, &mut held, request(&[CREATE]))
            .await
            .expect("the registration is accepted")
    });

    assert!(held.holds(&registered.reg_id));
    assert_eq!(held.count(), 1);
    assert_eq!(
        held.renewals(),
        vec![RegRenewal {
            reg_id: registered.reg_id,
            advertised_credits: 0
        }]
    );
}

#[tokio::test]
async fn a_refused_registration_writes_nothing_and_the_session_holds_nothing() {
    let fixture = fixture().await;
    let mut held = SessionRegistrations::default();
    let elsewhere = instance("session-2", "billing-app");

    let refused = with_sessions!(&fixture, |sessions| {
        sessions
            .register(&elsewhere, &mut held, request(&[CREATE]))
            .await
            .expect_err("the cluster default allows only orders-app")
    });

    assert!(
        matches!(
            refused,
            RegisterError::Refused(RegisterRefused::ServeDenied { .. })
        ),
        "{refused:?}"
    );
    assert_eq!(fixture.backend.take_calls(), Vec::new());
    assert_eq!(held.count(), 0);
}

#[tokio::test]
async fn a_registration_the_backend_refuses_leaves_the_session_holding_nothing() {
    let fixture = fixture().await;
    let mut held = SessionRegistrations::default();
    fixture.backend.fail(FailingMethod::Register, 1);

    let failed = with_sessions!(&fixture, |sessions| {
        sessions
            .register(&fixture.instance, &mut held, request(&[CREATE]))
            .await
            .expect_err("the Backend was never written to")
    });

    assert!(matches!(failed, RegisterError::Backend(_)), "{failed:?}");
    assert_eq!(held.count(), 0);
}

#[tokio::test]
async fn a_resume_rebinds_the_registration_to_the_new_session_and_node() {
    let first = fixture().await;
    let mut held = SessionRegistrations::default();
    let registered = with_sessions!(&first, |sessions| {
        sessions
            .register(&first.instance, &mut held, request(&[CREATE]))
            .await
            .expect("the registration is accepted")
    });
    let elsewhere = Fixture {
        instance: instance("session-2", "orders-app"),
        node_id: NodeId::generate(),
        ..first
    };
    let mut resumed_held = SessionRegistrations::default();

    let resumed = with_sessions!(&elsewhere, |sessions| {
        sessions
            .resume(
                &elsewhere.instance,
                &mut resumed_held,
                ResumeRequest {
                    registrations: vec![RegistrationRequest {
                        reg_id: Some(registered.reg_id.to_string()),
                        capacity: 8,
                        ..request(&[CREATE])
                    }],
                    in_flight: Vec::new(),
                },
            )
            .await
            .expect("the resume is carried out")
    });

    assert_eq!(resumed.registrations.len(), 1);
    let rebound = resumed.registrations[0]
        .as_ref()
        .expect("the registration is re-bound");
    assert_eq!(rebound.reg_id, registered.reg_id);
    let (stored, credits, _) = elsewhere
        .backend
        .registration(&registered.reg_id)
        .expect("the Backend holds it");
    assert_eq!(stored.session_id, elsewhere.instance.session_id);
    assert_eq!(stored.node_id, elsewhere.node_id);
    assert_eq!(stored.capacity, 8);
    assert_eq!(
        credits, 4,
        "the re-bound registration keeps the credits it advertised"
    );
    assert_eq!(resumed_held.count(), 1);
}

/// A node where `orders-app` registered `CREATE` on `session-1`.
async fn registered_by_the_owner() -> (Fixture, Registered) {
    let owner = fixture().await;
    let mut held = SessionRegistrations::default();
    let registered = with_sessions_any_client_serves!(&owner, |sessions| {
        sessions
            .register(&owner.instance, &mut held, request(&[CREATE]))
            .await
            .expect("the registration is accepted")
    });
    (owner, registered)
}

/// A Session of another client than the one that owns the registration.
fn stranger() -> ResponderInstance {
    instance("session-2", "billing-app")
}

fn resume_of(reg_id: RegId, request: RegistrationRequest) -> ResumeRequest {
    ResumeRequest {
        registrations: vec![RegistrationRequest {
            reg_id: Some(reg_id.to_string()),
            ..request
        }],
        in_flight: Vec::new(),
    }
}

#[tokio::test]
async fn a_resume_that_names_another_clients_registration_is_refused_and_the_owner_keeps_it() {
    let (fixture, registered) = registered_by_the_owner().await;
    let before = fixture
        .backend
        .registration(&registered.reg_id)
        .expect("the Backend holds it");
    let mut held = SessionRegistrations::default();

    let resumed = with_sessions_any_client_serves!(&fixture, |sessions| {
        sessions
            .resume(
                &stranger(),
                &mut held,
                resume_of(registered.reg_id, request(&[CREATE])),
            )
            .await
            .expect("the resume is carried out")
    });

    assert_eq!(
        resumed.registrations,
        vec![Err(RegisterRefused::RegIdTaken {
            reg_id: registered.reg_id
        })]
    );
    assert_eq!(held.count(), 0, "the stranger's Session holds nothing");
    assert_eq!(
        fixture.backend.registration(&registered.reg_id),
        Some(before),
        "the registration is as the owner left it"
    );
}

#[tokio::test]
async fn a_register_that_names_another_clients_reg_id_is_refused_the_same_way() {
    let (fixture, registered) = registered_by_the_owner().await;
    let mut held = SessionRegistrations::default();

    let refused = with_sessions_any_client_serves!(&fixture, |sessions| {
        sessions
            .register(
                &stranger(),
                &mut held,
                RegistrationRequest {
                    reg_id: Some(registered.reg_id.to_string()),
                    ..request(&[CREATE])
                },
            )
            .await
            .expect_err("the reg_id belongs to another client")
    });

    assert!(
        matches!(
            &refused,
            RegisterError::Refused(RegisterRefused::RegIdTaken { reg_id })
                if *reg_id == registered.reg_id
        ),
        "{refused:?}"
    );
    assert_eq!(held.count(), 0);
}

#[tokio::test]
async fn a_foreign_registration_in_a_resume_does_not_keep_the_registrations_after_it_from_being_re_bound()
 {
    let (fixture, registered) = registered_by_the_owner().await;
    let mut held = SessionRegistrations::default();

    let resumed = with_sessions_any_client_serves!(&fixture, |sessions| {
        sessions
            .resume(
                &stranger(),
                &mut held,
                ResumeRequest {
                    registrations: vec![
                        RegistrationRequest {
                            reg_id: Some(registered.reg_id.to_string()),
                            ..request(&[CREATE])
                        },
                        request(&[LOOKUP]),
                    ],
                    in_flight: Vec::new(),
                },
            )
            .await
            .expect("the resume is carried out")
    });

    assert_eq!(
        resumed.registrations[0],
        Err(RegisterRefused::RegIdTaken {
            reg_id: registered.reg_id
        })
    );
    assert!(resumed.registrations[1].is_ok());
    assert_eq!(held.count(), 1);
}

#[tokio::test]
async fn the_owner_still_re_binds_its_registration_after_a_foreign_resume_was_refused() {
    let (fixture, registered) = registered_by_the_owner().await;
    let mut stranger_held = SessionRegistrations::default();
    with_sessions_any_client_serves!(&fixture, |sessions| {
        sessions
            .resume(
                &stranger(),
                &mut stranger_held,
                resume_of(registered.reg_id, request(&[CREATE])),
            )
            .await
            .expect("the resume is carried out")
    });
    let owner_again = instance("session-3", "orders-app");
    let mut held = SessionRegistrations::default();

    let resumed = with_sessions_any_client_serves!(&fixture, |sessions| {
        sessions
            .resume(
                &owner_again,
                &mut held,
                resume_of(registered.reg_id, request(&[CREATE])),
            )
            .await
            .expect("the resume is carried out")
    });

    assert_eq!(
        resumed.registrations.len(),
        1,
        "one answer for the one registration"
    );
    assert_eq!(
        resumed.registrations[0]
            .as_ref()
            .expect("the owner's registration is re-bound")
            .reg_id,
        registered.reg_id
    );
    let (stored, _, _) = fixture
        .backend
        .registration(&registered.reg_id)
        .expect("the Backend holds it");
    assert_eq!(stored.session_id, owner_again.session_id);
    assert_eq!(stored.client_id, "orders-app");
}

#[tokio::test]
async fn a_resume_refuses_one_registration_without_refusing_the_others() {
    let fixture = fixture().await;
    let mut held = SessionRegistrations::default();

    let resumed = with_sessions!(&fixture, |sessions| {
        sessions
            .resume(
                &fixture.instance,
                &mut held,
                ResumeRequest {
                    registrations: vec![
                        request(&[CREATE]),
                        RegistrationRequest {
                            capacity: 0,
                            ..request(&[LOOKUP])
                        },
                    ],
                    in_flight: Vec::new(),
                },
            )
            .await
            .expect("the resume is carried out")
    });

    assert!(resumed.registrations[0].is_ok());
    assert!(
        matches!(&resumed.registrations[1], Err(RegisterRefused::Capacity(_))),
        "{:?}",
        resumed.registrations[1]
    );
    assert_eq!(held.count(), 1);
}

/// A node whose responder claimed one attempt, with the call and the attempt's ref.
pub(super) struct Running {
    pub(super) fixture: Fixture,
    held: SessionRegistrations,
    reg_id: RegId,
    pub(super) call_id: CallId,
    pub(super) attempt: AttemptRef,
}

async fn running() -> Running {
    running_on(fixture().await).await
}

pub(super) async fn running_on(fixture: Fixture) -> Running {
    running_with(fixture, |_policy| {}).await
}

/// Like `running_on`, for a call whose policy snapshot `adjust` changes.
async fn running_with(
    fixture: Fixture,
    adjust: impl FnOnce(&mut ostrel_proto::ostrel::internal::v1::PolicySnapshot),
) -> Running {
    running_shaped(fixture, adjust, |_record| {}).await
}

/// Like `running_with`, for a call whose record `shape` changes too.
pub(super) async fn running_shaped(
    fixture: Fixture,
    adjust: impl FnOnce(&mut ostrel_proto::ostrel::internal::v1::PolicySnapshot),
    shape: impl FnOnce(&mut ostrel_proto::ostrel::internal::v1::CallRecordInit),
) -> Running {
    let mut held = SessionRegistrations::default();
    let registered = with_sessions!(&fixture, |sessions| {
        sessions
            .register(&fixture.instance, &mut held, request(&[CREATE]))
            .await
            .expect("the registration is accepted")
    });
    held.grant_more(&registered.reg_id, 4)
        .expect("the Session holds it");
    let deadline =
        Ts::try_from(LOCAL_START_MICROS + 3_600_000_000).expect("the test deadline is valid");
    let call_id = queued_call_shaped(&fixture, adjust, shape, deadline, None).await;
    let invocations = with_sessions!(&fixture, |sessions| {
        sessions
            .claim(&fixture.instance, &mut held, &registered.reg_id)
            .await
            .expect("the claim is answered")
    });
    let attempt = invocations
        .first()
        .expect("the claim takes the queued invocation")
        .attempt_ref
        .clone();
    Running {
        fixture,
        held,
        reg_id: registered.reg_id,
        call_id,
        attempt,
    }
}

/// Admits and dispatches one call of `Create` to the `eu` queue, as the admission and the dispatch do.
async fn queued_call(fixture: &Fixture) -> CallId {
    queued_call_with(fixture, |_policy| {}).await
}

/// Like `queued_call`, for a call whose policy snapshot `adjust` changes.
async fn queued_call_with(
    fixture: &Fixture,
    adjust: impl FnOnce(&mut ostrel_proto::ostrel::internal::v1::PolicySnapshot),
) -> CallId {
    let deadline =
        Ts::try_from(LOCAL_START_MICROS + 3_600_000_000).expect("the test deadline is valid");
    queued_call_expiring_at(fixture, adjust, deadline).await
}

/// A call of `Create` queued in `eu` whose queue expiry is `queue_expires_at`.
async fn queued_call_expiring_at(
    fixture: &Fixture,
    adjust: impl FnOnce(&mut ostrel_proto::ostrel::internal::v1::PolicySnapshot),
    queue_expires_at: Ts,
) -> CallId {
    queued_call_avoiding(fixture, adjust, queue_expires_at, None).await
}
/// A call queued for group `eu` that the Session `avoid_session` may not claim while it is a second old.
async fn queued_call_avoiding(
    fixture: &Fixture,
    adjust: impl FnOnce(&mut ostrel_proto::ostrel::internal::v1::PolicySnapshot),
    queue_expires_at: Ts,
    avoid_session: Option<SessionId>,
) -> CallId {
    queued_call_shaped(
        fixture,
        adjust,
        |_record| {},
        queue_expires_at,
        avoid_session,
    )
    .await
}

/// Like `queued_call_avoiding`, for a call whose record `shape` changes too.
async fn queued_call_shaped(
    fixture: &Fixture,
    adjust: impl FnOnce(&mut ostrel_proto::ostrel::internal::v1::PolicySnapshot),
    shape: impl FnOnce(&mut ostrel_proto::ostrel::internal::v1::CallRecordInit),
    queue_expires_at: Ts,
    avoid_session: Option<SessionId>,
) -> CallId {
    use ostrel_backend::types::{DispatchSpec, NewCall, Target};
    use ostrel_gateway_proto::ostrel::Dispatch;
    use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
    use ostrel_proto::ostrel::internal::v1::{CallRecordInit, PolicySnapshot};

    let call_id = CallId::generate();
    let deadline =
        Ts::try_from(LOCAL_START_MICROS + 3_600_000_000).expect("the test deadline is valid");
    let mut policy = PolicySnapshot {
        dispatch: Dispatch::Unicast.into(),
        max_response_bytes: 1024,
        ..PolicySnapshot::default()
    };
    adjust(&mut policy);
    let mut record = CallRecordInit {
        call_id: call_id.to_string(),
        op_id: CREATE.to_owned(),
        contract: "acme.orders.v1".to_owned(),
        revision: 1,
        exchange_pattern: ExchangePattern::RequestResponse.into(),
        policy: Some(policy),
        ..CallRecordInit::default()
    };
    shape(&mut record);
    fixture
        .backend
        .admit(NewCall {
            forwarded_token: None,
            call_id,
            op: op(CREATE),
            record,
            deadline,
            dispatch_grace: Duration::from_secs(5),
            dedup: None,
            quotas: Vec::new(),
            span_id: SpanId::try_from([1; 8]).unwrap(),
        })
        .await
        .expect("the test call is admitted");
    fixture
        .backend
        .dispatch(
            &call_id,
            DispatchSpec {
                prefer: None,
                target: Target::Group {
                    span_id: SpanId::from_nonzero(NonZeroU64::MIN),
                    branch: Branch::Unicast,
                    group: "eu".parse().expect("the test group name is valid"),
                },
                attempt: AttemptNumber::FIRST,
                queue_expires_at,
                avoid_session,
                collect: None,
            },
        )
        .await
        .expect("the test call is queued");
    call_id
}

#[tokio::test]
async fn a_registration_without_credits_claims_nothing_and_reaches_no_backend() {
    let fixture = fixture().await;
    let mut held = SessionRegistrations::default();
    let registered = with_sessions!(&fixture, |sessions| {
        sessions
            .register(&fixture.instance, &mut held, request(&[CREATE]))
            .await
            .expect("the registration is accepted")
    });
    queued_call(&fixture).await;
    fixture.backend.take_calls();

    let claimed = with_sessions!(&fixture, |sessions| {
        sessions
            .claim(&fixture.instance, &mut held, &registered.reg_id)
            .await
            .expect("a claim of nothing is no failure")
    });

    assert_eq!(claimed, Vec::new());
    assert_eq!(fixture.backend.take_calls(), Vec::new());
}

#[tokio::test]
async fn the_node_claims_only_as_many_invocations_as_the_registration_has_credits() {
    let fixture = fixture().await;
    let mut held = SessionRegistrations::default();
    let registered = with_sessions!(&fixture, |sessions| {
        sessions
            .register(&fixture.instance, &mut held, request(&[CREATE]))
            .await
            .expect("the registration is accepted")
    });
    held.grant_more(&registered.reg_id, 2)
        .expect("the Session holds it");
    queued_call(&fixture).await;
    fixture.backend.take_calls();

    with_sessions!(&fixture, |sessions| {
        sessions
            .claim(&fixture.instance, &mut held, &registered.reg_id)
            .await
            .expect("the claim is answered")
    });

    let claims: Vec<u32> = fixture
        .backend
        .take_calls()
        .into_iter()
        .filter_map(|call| {
            if let FakeCall::ClaimInvocations(request) = call {
                Some(request.max)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(claims, vec![2]);
}

#[tokio::test]
async fn a_claimed_invocation_spends_a_credit_and_counts_as_in_flight() {
    let mut running = running().await;

    assert_eq!(
        running.held.renewals(),
        vec![RegRenewal {
            reg_id: running.reg_id,
            advertised_credits: 3
        }]
    );
    assert_eq!(
        running.held.grant_more(&running.reg_id, 4),
        Ok(Granted {
            credits: 3,
            refused: 4
        }),
        "the attempt in flight leaves room for three credits"
    );
}

#[tokio::test]
async fn a_claim_for_a_registration_the_session_does_not_hold_is_refused() {
    let fixture = fixture().await;
    let mut held = SessionRegistrations::default();
    let reg_id = RegId::generate();

    let refused = with_sessions!(&fixture, |sessions| {
        sessions
            .claim(&fixture.instance, &mut held, &reg_id)
            .await
            .expect_err("the Session holds no such registration")
    });

    assert!(
        matches!(
            refused,
            RegistrationError::UnknownRegistration(UnknownRegistration { reg_id: named })
                if named == reg_id
        ),
        "{refused:?}"
    );
}

#[tokio::test]
async fn a_claim_the_node_repeats_after_a_failure_carries_the_same_claim_id() {
    let fixture = fixture().await;
    let mut held = SessionRegistrations::default();
    let registered = with_sessions!(&fixture, |sessions| {
        sessions
            .register(&fixture.instance, &mut held, request(&[CREATE]))
            .await
            .expect("the registration is accepted")
    });
    held.grant_more(&registered.reg_id, 2)
        .expect("the Session holds it");
    queued_call(&fixture).await;
    fixture.backend.fail(FailingMethod::ClaimInvocations, 1);
    fixture.backend.take_calls();

    with_sessions!(&fixture, |sessions| {
        sessions
            .claim(&fixture.instance, &mut held, &registered.reg_id)
            .await
            .expect_err("the claim was never sent");
        sessions
            .claim(&fixture.instance, &mut held, &registered.reg_id)
            .await
            .expect("the repeated claim is answered");
    });

    let claim_ids: Vec<String> = fixture
        .backend
        .take_calls()
        .into_iter()
        .filter_map(|call| {
            if let FakeCall::ClaimInvocations(request) = call {
                Some(request.claim_id.to_string())
            } else {
                None
            }
        })
        .collect();
    assert_eq!(claim_ids.len(), 2);
    assert_eq!(claim_ids[0], claim_ids[1]);
}

#[tokio::test]
async fn a_claim_whose_answer_was_lost_is_repeated_as_the_same_claim_whatever_the_credits_became() {
    let fixture = fixture().await;
    let mut held = SessionRegistrations::default();
    let registered = with_sessions!(&fixture, |sessions| {
        sessions
            .register(&fixture.instance, &mut held, request(&[CREATE]))
            .await
            .expect("the registration is accepted")
    });
    held.grant_more(&registered.reg_id, 2)
        .expect("the Session holds it");
    let call_id = queued_call(&fixture).await;
    fixture.backend.fail(FailingMethod::ClaimAnswerLost, 1);
    fixture.backend.take_calls();

    let lost = with_sessions!(&fixture, |sessions| {
        sessions
            .claim(&fixture.instance, &mut held, &registered.reg_id)
            .await
            .expect_err("the answer of the claim was lost")
    });
    held.grant_more(&registered.reg_id, 1)
        .expect("the Session holds it");
    let replayed = with_sessions!(&fixture, |sessions| {
        sessions
            .claim(&fixture.instance, &mut held, &registered.reg_id)
            .await
            .expect("the repeated claim is answered")
    });

    assert!(
        matches!(
            lost,
            RegistrationError::Backend(BackendError::Ambiguous { .. })
        ),
        "{lost:?}"
    );
    assert_eq!(
        replayed
            .iter()
            .map(|invocation| invocation.attempt_ref.call_id)
            .collect::<Vec<_>>(),
        vec![call_id],
        "the claim the Backend made is the one that is answered"
    );
    let claims: Vec<(String, u32)> = fixture
        .backend
        .take_calls()
        .into_iter()
        .filter_map(|call| {
            if let FakeCall::ClaimInvocations(request) = call {
                Some((request.claim_id.to_string(), request.max))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(claims.len(), 2);
    assert_eq!(
        claims[0], claims[1],
        "a replay is the claim it repeats, down to the invocations it may take"
    );
}

/// Every claim id a claim call of the Backend carried, in order.
fn claim_ids_of(fixture: &Fixture) -> Vec<String> {
    fixture
        .backend
        .take_calls()
        .into_iter()
        .filter_map(|call| {
            if let FakeCall::ClaimInvocations(request) = call {
                Some(request.claim_id.to_string())
            } else {
                None
            }
        })
        .collect()
}

/// A Session whose registration of two credits has a call to claim, and the local clock the node reads.
async fn holding_a_call_to_claim() -> (
    Fixture,
    Arc<ManualClock>,
    SessionRegistrations,
    RegId,
    CallId,
) {
    let local = local_clock();
    let fixture = fixture_reading(backend_clock(), Arc::<ManualClock>::clone(&local)).await;
    let mut held = SessionRegistrations::default();
    let registered = with_sessions!(&fixture, |sessions| {
        sessions
            .register(&fixture.instance, &mut held, request(&[CREATE]))
            .await
            .expect("the registration is accepted")
    });
    held.grant_more(&registered.reg_id, 2)
        .expect("the Session holds it");
    let call_id = queued_call(&fixture).await;
    fixture.backend.take_calls();
    (fixture, local, held, registered.reg_id, call_id)
}

#[tokio::test]
async fn a_claim_whose_answer_was_lost_is_repeated_as_the_same_claim_up_to_the_edge_of_the_replay_window()
 {
    let local = SteppedClock::new();
    let (fixture, mut held, reg_id, call_id) =
        holding_a_call_to_claim_reading(Arc::clone(&local)).await;
    lose_the_answer_of_a_claim(&fixture, &mut held, &reg_id).await;
    local.pass(
        ostrel_backend::CLAIM_REPLAY_WINDOW
            .checked_sub(Duration::from_micros(1))
            .expect("the window is longer than a microsecond"),
    );

    let replayed = with_sessions!(&fixture, |sessions| {
        sessions
            .claim(&fixture.instance, &mut held, &reg_id)
            .await
            .expect("the repeat is answered")
    });

    let claim_ids = claim_ids_of(&fixture);
    assert_eq!(claim_ids.len(), 2);
    assert_eq!(claim_ids[0], claim_ids[1]);
    assert_eq!(
        replayed
            .iter()
            .map(|invocation| invocation.attempt_ref.call_id)
            .collect::<Vec<_>>(),
        vec![call_id]
    );
}

#[tokio::test(start_paused = true)]
async fn a_repeat_the_backend_takes_as_a_new_claim_because_its_window_ended_first_has_every_invocation_it_returns_sent()
 {
    let (fixture, _local, mut held, reg_id, first_call) = holding_a_call_to_claim().await;
    fixture.backend.fail(FailingMethod::ClaimAnswerLost, 1);
    with_sessions!(&fixture, |sessions| {
        sessions
            .claim(&fixture.instance, &mut held, &reg_id)
            .await
            .expect_err("the answer of the claim was lost");
    });
    fixture.backend.forget_claim_replays();
    let later_call = queued_call(&fixture).await;

    let repeated = with_sessions!(&fixture, |sessions| {
        sessions
            .claim(&fixture.instance, &mut held, &reg_id)
            .await
            .expect("the repeat is answered")
    });

    assert_eq!(
        repeated
            .iter()
            .map(|invocation| invocation.attempt_ref.call_id)
            .collect::<Vec<_>>(),
        vec![later_call],
        "the repeat was a new claim for the call queued since, and its invocation is sent"
    );
    assert!(held.holds_attempt(&repeated[0].attempt_ref));
    assert!(
        !held.holds_attempt(&AttemptRef {
            call_id: first_call,
            branch: Branch::Unicast,
            attempt: AttemptNumber::FIRST,
        }),
        "what the lost claim took is recovered by its lease"
    );
    assert_eq!(held.unanswered_claims(), Vec::new());
}

#[tokio::test]
async fn a_claim_whose_answer_was_lost_is_given_up_once_the_replay_window_has_passed_and_the_registration_claims_afresh()
 {
    let local = SteppedClock::new();
    let (fixture, mut held, reg_id, _call_id) =
        holding_a_call_to_claim_reading(Arc::clone(&local)).await;
    lose_the_answer_of_a_claim(&fixture, &mut held, &reg_id).await;
    local.pass(ostrel_backend::CLAIM_REPLAY_WINDOW);

    let afresh = with_sessions!(&fixture, |sessions| {
        sessions
            .claim(&fixture.instance, &mut held, &reg_id)
            .await
            .expect("a new claim is answered")
    });

    let claim_ids = claim_ids_of(&fixture);
    assert_eq!(claim_ids.len(), 2, "the old claim is not sent again");
    assert_ne!(claim_ids[0], claim_ids[1]);
    assert_eq!(
        afresh,
        Vec::new(),
        "what the lost claim took is not repeated"
    );
    assert_eq!(held.unanswered_claims(), Vec::new());
}

#[tokio::test]
async fn the_replay_window_of_a_lost_claim_runs_on_monotonic_time_and_not_on_the_local_clock() {
    let local = SteppedClock::new();
    let (fixture, mut held, reg_id, call_id) =
        holding_a_call_to_claim_reading(Arc::clone(&local)).await;
    lose_the_answer_of_a_claim(&fixture, &mut held, &reg_id).await;
    local.step_wall(ostrel_backend::CLAIM_REPLAY_WINDOW);

    let replayed = with_sessions!(&fixture, |sessions| {
        sessions
            .claim(&fixture.instance, &mut held, &reg_id)
            .await
            .expect("the repeat is answered")
    });

    let claim_ids = claim_ids_of(&fixture);
    assert_eq!(claim_ids.len(), 2);
    assert_eq!(
        claim_ids[0], claim_ids[1],
        "a local clock that jumped a whole window ahead does not end the window of the claim"
    );
    assert_eq!(
        replayed
            .iter()
            .map(|invocation| invocation.attempt_ref.call_id)
            .collect::<Vec<_>>(),
        vec![call_id]
    );
}

#[tokio::test]
async fn a_lost_claim_is_given_up_when_a_window_of_monotonic_time_has_passed_whatever_the_local_clock_says()
 {
    let local = SteppedClock::new();
    let (fixture, mut held, reg_id, _call_id) =
        holding_a_call_to_claim_reading(Arc::clone(&local)).await;
    lose_the_answer_of_a_claim(&fixture, &mut held, &reg_id).await;
    local.pass_monotonic_only(ostrel_backend::CLAIM_REPLAY_WINDOW);

    let afresh = with_sessions!(&fixture, |sessions| {
        sessions
            .claim(&fixture.instance, &mut held, &reg_id)
            .await
            .expect("a new claim is answered")
    });

    let claim_ids = claim_ids_of(&fixture);
    assert_eq!(claim_ids.len(), 2, "the old claim is not sent again");
    assert_ne!(claim_ids[0], claim_ids[1]);
    assert_eq!(afresh, Vec::new());
    assert_eq!(held.unanswered_claims(), Vec::new());
}

/// A Session whose registration has a call to claim, on a node whose local clock is `local`.
async fn holding_a_call_to_claim_reading(
    local: Arc<SteppedClock>,
) -> (Fixture, SessionRegistrations, RegId, CallId) {
    let fixture = fixture_reading(backend_clock(), local).await;
    let mut held = SessionRegistrations::default();
    let registered = with_sessions!(&fixture, |sessions| {
        sessions
            .register(&fixture.instance, &mut held, request(&[CREATE]))
            .await
            .expect("the registration is accepted")
    });
    held.grant_more(&registered.reg_id, 2)
        .expect("the Session holds it");
    let call_id = queued_call(&fixture).await;
    fixture.backend.take_calls();
    (fixture, held, registered.reg_id, call_id)
}

async fn lose_the_answer_of_a_claim(
    fixture: &Fixture,
    held: &mut SessionRegistrations,
    reg_id: &RegId,
) {
    fixture.backend.fail(FailingMethod::ClaimAnswerLost, 1);
    with_sessions!(fixture, |sessions| {
        sessions
            .claim(&fixture.instance, held, reg_id)
            .await
            .expect_err("the answer of the claim was lost");
    });
}

#[tokio::test(start_paused = true)]
async fn a_lost_claim_is_given_up_once_the_nodes_monotonic_reading_has_moved_a_whole_replay_window_though_the_runtime_stood_still()
 {
    let local = SteppedClock::new();
    let (fixture, mut held, reg_id, _call_id) =
        holding_a_call_to_claim_reading(Arc::clone(&local)).await;
    lose_the_answer_of_a_claim(&fixture, &mut held, &reg_id).await;
    local.pass(ostrel_backend::CLAIM_REPLAY_WINDOW);

    let afresh = with_sessions!(&fixture, |sessions| {
        sessions
            .claim(&fixture.instance, &mut held, &reg_id)
            .await
            .expect("a new claim is answered")
    });

    let claim_ids = claim_ids_of(&fixture);
    assert_eq!(claim_ids.len(), 2, "the old claim is not sent again");
    assert_ne!(claim_ids[0], claim_ids[1]);
    assert_eq!(afresh, Vec::new());
    assert_eq!(held.unanswered_claims(), Vec::new());
}

#[tokio::test(start_paused = true)]
async fn a_lost_claim_is_repeated_as_the_same_claim_while_the_nodes_monotonic_reading_is_a_microsecond_short_of_the_window_whatever_the_runtime_and_the_wall_say()
 {
    let local = SteppedClock::new();
    let (fixture, mut held, reg_id, call_id) =
        holding_a_call_to_claim_reading(Arc::clone(&local)).await;
    lose_the_answer_of_a_claim(&fixture, &mut held, &reg_id).await;
    local.pass_monotonic_only(
        ostrel_backend::CLAIM_REPLAY_WINDOW
            .checked_sub(Duration::from_micros(1))
            .expect("the window is longer than a microsecond"),
    );
    local.step_wall(ostrel_backend::CLAIM_REPLAY_WINDOW);
    tokio::time::advance(ostrel_backend::CLAIM_REPLAY_WINDOW).await;

    let replayed = with_sessions!(&fixture, |sessions| {
        sessions
            .claim(&fixture.instance, &mut held, &reg_id)
            .await
            .expect("the repeat is answered")
    });

    let claim_ids = claim_ids_of(&fixture);
    assert_eq!(claim_ids.len(), 2);
    assert_eq!(claim_ids[0], claim_ids[1]);
    assert_eq!(
        replayed
            .iter()
            .map(|invocation| invocation.attempt_ref.call_id)
            .collect::<Vec<_>>(),
        vec![call_id]
    );
}

#[tokio::test]
async fn a_repeat_that_fails_again_inside_the_window_is_not_an_error_the_session_reports_again() {
    let (fixture, _local, mut held, reg_id, _call_id) = holding_a_call_to_claim().await;
    fixture.backend.fail(FailingMethod::ClaimAnswerLost, 2);

    let (first, again) = with_sessions!(&fixture, |sessions| {
        (
            sessions.claim(&fixture.instance, &mut held, &reg_id).await,
            sessions.claim(&fixture.instance, &mut held, &reg_id).await,
        )
    });

    assert!(
        matches!(
            first,
            Err(RegistrationError::Backend(BackendError::Ambiguous { .. }))
        ),
        "{first:?}"
    );
    assert_eq!(again.expect("the repeat reports nothing"), Vec::new());
    let claim_ids = claim_ids_of(&fixture);
    assert_eq!(claim_ids.len(), 2, "the repeat was sent");
    assert_eq!(claim_ids[0], claim_ids[1]);
    assert_eq!(held.unanswered_claims(), vec![reg_id], "and is still owed");
}

#[tokio::test]
async fn a_claim_whose_answer_was_lost_is_repeated_for_a_registration_whose_deregister_failed_and_returns_what_the_backend_made_of_it()
 {
    let (fixture, _local, mut held, reg_id, call_id) = holding_a_call_to_claim().await;
    fixture.backend.fail(FailingMethod::ClaimAnswerLost, 1);
    with_sessions!(&fixture, |sessions| {
        sessions
            .claim(&fixture.instance, &mut held, &reg_id)
            .await
            .expect_err("the answer of the claim was lost");
    });
    fixture.backend.fail(FailingMethod::Deregister, 1);

    let (deregistered, replayed) = with_sessions!(&fixture, |sessions| {
        (
            sessions.deregister(&mut held, &reg_id).await,
            sessions
                .claim(&fixture.instance, &mut held, &reg_id)
                .await
                .expect("the repeat is sent: the Backend still holds the registration"),
        )
    });

    assert!(
        matches!(deregistered, Err(RegistrationError::Backend(_))),
        "{deregistered:?}"
    );
    assert_eq!(
        replayed
            .iter()
            .map(|invocation| invocation.attempt_ref.call_id)
            .collect::<Vec<_>>(),
        vec![call_id]
    );
    assert_eq!(held.unanswered_claims(), Vec::new());
    assert!(held.holds_attempt(&replayed[0].attempt_ref));
}

#[tokio::test]
async fn a_heartbeat_renews_the_leases_of_the_sessions_registrations_with_the_credits_they_advertise()
 {
    let fixture = fixture().await;
    let mut held = SessionRegistrations::default();
    let registered = with_sessions!(&fixture, |sessions| {
        sessions
            .register(&fixture.instance, &mut held, request(&[CREATE]))
            .await
            .expect("the registration is accepted")
    });
    held.grant_more(&registered.reg_id, 3)
        .expect("the Session holds it");

    let leases = with_sessions!(&fixture, |sessions| {
        sessions
            .renew(&fixture.instance, &mut held)
            .await
            .expect("the renewal is answered")
    });

    assert_eq!(
        leases,
        vec![(
            registered.reg_id,
            LeaseState::Ok {
                expires_at: lease_end(&fixture)
            }
        )]
    );
    assert_eq!(
        fixture
            .backend
            .registration(&registered.reg_id)
            .expect("the Backend holds it")
            .1,
        3,
        "the credits the ledger holds are the ones the Backend advertises"
    );
}

#[tokio::test]
async fn the_credits_a_renewal_reports_are_the_ones_the_membership_returns() {
    let fixture = fixture().await;
    let mut held = SessionRegistrations::default();
    let registered = with_sessions!(&fixture, |sessions| {
        sessions
            .register(&fixture.instance, &mut held, request(&[CREATE]))
            .await
            .expect("the registration is accepted")
    });
    held.grant_more(&registered.reg_id, 3)
        .expect("the Session holds it");
    with_sessions!(&fixture, |sessions| {
        sessions
            .renew(&fixture.instance, &mut held)
            .await
            .expect("the renewal is answered")
    });

    let members = fixture
        .backend
        .members(&op(CREATE), &asking_node())
        .await
        .expect("the fake answers its membership");

    assert_eq!(
        members,
        vec![GroupInfo {
            group: "eu".parse().unwrap(),
            live_registrations: 1,
            advertised_credits: 3,
            running_attempts: 0,
            local_registrations: 0,
            local_credits: 0,
        }]
    );
}

#[tokio::test]
async fn a_registration_the_backend_lost_leaves_the_session() {
    let fixture = fixture().await;
    let mut held = SessionRegistrations::default();
    let registered = with_sessions!(&fixture, |sessions| {
        sessions
            .register(&fixture.instance, &mut held, request(&[CREATE]))
            .await
            .expect("the registration is accepted")
    });
    fixture
        .backend
        .deregister(&registered.reg_id)
        .await
        .expect("the fake forgets it");

    let leases = with_sessions!(&fixture, |sessions| {
        sessions
            .renew(&fixture.instance, &mut held)
            .await
            .expect("the renewal is answered")
    });

    assert_eq!(leases, vec![(registered.reg_id, LeaseState::Gone)]);
    assert_eq!(held.count(), 0);
}

#[tokio::test]
async fn a_session_with_no_registration_renews_nothing_and_reaches_no_backend() {
    let fixture = fixture().await;
    let mut held = SessionRegistrations::default();
    fixture.backend.take_calls();

    let leases = with_sessions!(&fixture, |sessions| {
        sessions
            .renew(&fixture.instance, &mut held)
            .await
            .expect("there is nothing to renew")
    });

    assert_eq!(leases, Vec::new());
    assert_eq!(fixture.backend.take_calls(), Vec::new());
}

#[tokio::test]
async fn a_deregistration_removes_the_registration_from_the_backend_and_the_session() {
    let fixture = fixture().await;
    let mut held = SessionRegistrations::default();
    let registered = with_sessions!(&fixture, |sessions| {
        sessions
            .register(&fixture.instance, &mut held, request(&[CREATE]))
            .await
            .expect("the registration is accepted")
    });

    with_sessions!(&fixture, |sessions| {
        sessions
            .deregister(&mut held, &registered.reg_id)
            .await
            .expect("the registration is removed");
    });

    assert_eq!(held.count(), 0);
    assert_eq!(fixture.backend.registration(&registered.reg_id), None);
}

#[tokio::test]
async fn a_deregistration_of_a_registration_the_session_does_not_hold_is_refused() {
    let fixture = fixture().await;
    let mut held = SessionRegistrations::default();
    let reg_id = RegId::generate();

    let refused = with_sessions!(&fixture, |sessions| {
        sessions
            .deregister(&mut held, &reg_id)
            .await
            .expect_err("the Session holds no such registration")
    });

    assert!(
        matches!(refused, RegistrationError::UnknownRegistration(_)),
        "{refused:?}"
    );
    assert_eq!(fixture.backend.take_calls(), Vec::new());
}

#[tokio::test]
async fn a_heartbeat_rebinds_an_in_flight_attempt_to_the_session_that_reports_it() {
    let mut running = running().await;
    let elsewhere = instance("session-2", "orders-app");

    let states = with_sessions!(&running.fixture, |sessions| {
        sessions
            .rebind_attempts(
                &elsewhere,
                &mut running.held,
                std::slice::from_ref(&running.attempt),
            )
            .await
            .expect("the heartbeat is answered")
    });

    assert_eq!(
        states,
        vec![(running.attempt.clone(), AttemptState::Running)]
    );
    let record = running
        .fixture
        .backend
        .attempt_of(&running.call_id)
        .expect("the attempt is claimed");
    assert_eq!(record.session_id, elsewhere.session_id);
    assert_eq!(record.node_id, running.fixture.node_id);
    assert_eq!(record.lease_expires_at, lease_end(&running.fixture));
}

#[tokio::test]
async fn a_resume_rebinds_the_in_flight_attempts_and_reports_the_ones_that_are_gone() {
    let mut running = running().await;
    let gone = AttemptRef {
        call_id: CallId::generate(),
        branch: Branch::Unicast,
        attempt: AttemptNumber::FIRST,
    };
    let elsewhere = instance("session-2", "orders-app");

    let resumed = with_sessions!(&running.fixture, |sessions| {
        sessions
            .resume(
                &elsewhere,
                &mut running.held,
                ResumeRequest {
                    registrations: Vec::new(),
                    in_flight: vec![running.attempt.clone(), gone.clone()],
                },
            )
            .await
            .expect("the resume is carried out")
    });

    assert_eq!(
        resumed.attempts,
        vec![
            (running.attempt.clone(), AttemptState::Running),
            (gone, AttemptState::Gone)
        ]
    );
}

#[tokio::test]
async fn an_attempt_a_heartbeat_reports_gone_frees_the_capacity_it_held() {
    let mut running = running().await;
    running
        .fixture
        .backend
        .deregister(&running.reg_id)
        .await
        .expect("the fake forgets the registration");
    let ended = AttemptRef {
        attempt: AttemptNumber::try_from(2).expect("two is an attempt number"),
        ..running.attempt.clone()
    };

    let states = with_sessions!(&running.fixture, |sessions| {
        sessions
            .rebind_attempts(
                &running.fixture.instance,
                &mut running.held,
                std::slice::from_ref(&ended),
            )
            .await
            .expect("the heartbeat is answered")
    });

    assert_eq!(states, vec![(ended, AttemptState::Gone)]);
}

#[tokio::test]
async fn a_heartbeat_without_attempts_reaches_no_backend() {
    let mut running = running().await;
    running.fixture.backend.take_calls();

    let states = with_sessions!(&running.fixture, |sessions| {
        sessions
            .rebind_attempts(&running.fixture.instance, &mut running.held, &[])
            .await
            .expect("there is nothing to renew")
    });

    assert_eq!(states, Vec::new());
    assert_eq!(running.fixture.backend.take_calls(), Vec::new());
}

#[tokio::test]
async fn a_heartbeat_never_carries_a_progress_report() {
    let mut running = running().await;
    running.fixture.backend.take_calls();

    with_sessions!(&running.fixture, |sessions| {
        sessions
            .rebind_attempts(
                &running.fixture.instance,
                &mut running.held,
                std::slice::from_ref(&running.attempt),
            )
            .await
            .expect("the heartbeat is answered")
    });

    let reports: Vec<AttemptProgress> = running
        .fixture
        .backend
        .take_calls()
        .into_iter()
        .filter_map(|call| {
            if let FakeCall::Progress(entries) = call {
                Some(entries)
            } else {
                None
            }
        })
        .flatten()
        .collect();
    assert_eq!(reports.len(), 1);
    assert_eq!(
        reports[0].progress, None,
        "a heartbeat without a report carries none"
    );
    assert_eq!(reports[0].lease_ttl, LEASE_TTL);
}

fn progress_entries(fixture: &Fixture) -> Vec<AttemptProgress> {
    fixture
        .backend
        .take_calls()
        .into_iter()
        .filter_map(|call| {
            if let FakeCall::Progress(entries) = call {
                Some(entries)
            } else {
                None
            }
        })
        .flatten()
        .collect()
}

fn report_id(number: u64) -> ReportId {
    ReportId::from_nonzero(NonZeroU64::new(number).expect("a test report id is not zero"))
}

fn report_of(percent: u32, message: &str, id: u64) -> ProgressReport {
    ProgressReport::new(Some(percent), message.to_owned(), report_id(id))
        .expect("the test report is valid")
}

#[tokio::test]
async fn a_heartbeat_hands_the_report_of_an_attempt_to_the_backend_with_the_attempt_it_names() {
    let mut running = running().await;
    running.fixture.backend.take_calls();
    let reported = AttemptHeartbeat {
        attempt: running.attempt.clone(),
        progress: Some(report_of(40, "four tenths", 1)),
    };

    let states = with_sessions!(&running.fixture, |sessions| {
        sessions
            .heartbeat_attempts(&running.fixture.instance, &mut running.held, &[reported])
            .await
            .expect("the heartbeat is answered")
    });

    assert_eq!(
        states,
        vec![(running.attempt.clone(), AttemptState::Running)]
    );
    let entries = progress_entries(&running.fixture);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].attempt_ref, running.attempt);
    assert_eq!(entries[0].session_id, running.fixture.instance.session_id);
    assert_eq!(entries[0].node_id, running.fixture.node_id);
    assert_eq!(entries[0].lease_ttl, LEASE_TTL);
    assert_eq!(
        entries[0]
            .progress
            .as_ref()
            .map(|reported| reported.progress.clone()),
        Some(Progress {
            percent: Some(40),
            message: "four tenths".to_owned(),
            at: None
        })
    );
}

async fn beat(
    running: &mut Running,
    entries: &[AttemptHeartbeat],
) -> Result<Vec<(AttemptRef, AttemptState)>, BackendError> {
    with_sessions!(&running.fixture, |sessions| {
        sessions
            .heartbeat_attempts(&running.fixture.instance, &mut running.held, entries)
            .await
    })
}

async fn progress_stamp(running: &Running) -> Option<Progress> {
    running
        .fixture
        .backend
        .call(&running.call_id)
        .await
        .expect("the fake reads the call")
        .expect("the call exists")
        .progress
        .filter(|progress| progress.at.is_some())
}

fn reporting(running: &Running, report: Option<ProgressReport>) -> AttemptHeartbeat {
    AttemptHeartbeat {
        attempt: running.attempt.clone(),
        progress: report,
    }
}

fn sent_ids(running: &Running) -> Vec<Option<ReportId>> {
    progress_entries(&running.fixture)
        .iter()
        .map(|entry| entry.progress.as_ref().map(|reported| reported.id))
        .collect()
}

#[tokio::test]
async fn a_report_whose_progress_call_may_have_been_applied_is_sent_again_with_its_id_and_recorded_once()
 {
    let clock = backend_clock();
    let mut running = running_on(fixture_on(Arc::clone(&clock)).await).await;
    running.fixture.backend.take_calls();
    running
        .fixture
        .backend
        .fail(FailingMethod::ProgressAnswerLost, 1);
    let report = reporting(&running, Some(report_of(40, "four tenths", 501)));
    let silent = reporting(&running, None);

    let lost = beat(&mut running, &[report]).await;
    assert!(
        matches!(lost, Err(BackendError::Ambiguous { .. })),
        "the first pass loses its answer: {lost:?}"
    );
    let stamped = progress_stamp(&running).await;
    assert!(stamped.is_some(), "the lost pass was applied");
    clock
        .advance(Duration::from_secs(1))
        .expect("test time stays in range");
    let states = beat(&mut running, std::slice::from_ref(&silent))
        .await
        .expect("the next pass is answered");
    let again = beat(&mut running, &[silent])
        .await
        .expect("the pass after it is answered");

    assert_eq!(
        states,
        vec![(running.attempt.clone(), AttemptState::Running)]
    );
    assert_eq!(again, states);
    assert_eq!(
        sent_ids(&running),
        vec![Some(report_id(501)), Some(report_id(501)), None],
        "the report goes again with its id at the next pass, and once answered no more"
    );
    assert_eq!(
        progress_stamp(&running).await,
        stamped,
        "the report is recorded once: the id the Backend already holds stamps nothing again"
    );
}

#[tokio::test]
async fn a_report_whose_progress_call_was_not_executed_is_sent_again_with_its_id_at_the_next_pass()
{
    let mut running = running().await;
    running.fixture.backend.take_calls();
    running.fixture.backend.fail(FailingMethod::Progress, 1);
    let report = reporting(&running, Some(report_of(40, "four tenths", 501)));
    let silent = reporting(&running, None);

    let refused = beat(&mut running, &[report]).await;
    assert!(
        matches!(refused, Err(BackendError::NotExecuted { .. })),
        "the first pass is not executed: {refused:?}"
    );
    assert_eq!(progress_stamp(&running).await, None, "nothing was applied");
    beat(&mut running, &[silent])
        .await
        .expect("the next pass is answered");

    assert_eq!(
        sent_ids(&running),
        vec![Some(report_id(501)), Some(report_id(501))]
    );
    assert!(
        progress_stamp(&running).await.is_some(),
        "the second pass recorded it"
    );
}

#[tokio::test]
async fn a_heartbeat_given_up_keeps_its_reports_to_go_again_and_tells_no_lease_gone() {
    let mut running = running().await;
    running.fixture.backend.take_calls();
    let report = reporting(&running, Some(report_of(40, "four tenths", 501)));
    let silent = reporting(&running, None);
    let begun = ResponderSessions::begin_heartbeat(
        &running.fixture.instance,
        &mut running.held,
        std::slice::from_ref(&report),
    );

    let booked = ResponderSessions::finish_heartbeat(
        &mut running.held,
        &begun,
        AskedHeartbeat::unanswered(),
    );

    assert!(
        matches!(booked, Err(BackendError::Ambiguous { .. })),
        "{booked:?}"
    );
    beat(&mut running, &[silent])
        .await
        .expect("the next pass is answered");
    assert_eq!(
        sent_ids(&running),
        vec![Some(report_id(501))],
        "the report of the given-up pass goes again with its id"
    );
}

#[tokio::test]
async fn a_newer_report_replaces_the_unanswered_older_one_which_is_never_sent_after_it() {
    let mut running = running().await;
    running.fixture.backend.take_calls();
    running
        .fixture
        .backend
        .fail(FailingMethod::ProgressAnswerLost, 1);
    let older = reporting(&running, Some(report_of(40, "four tenths", 501)));
    let newer = reporting(&running, Some(report_of(50, "half", 502)));
    let silent = reporting(&running, None);

    beat(&mut running, &[older])
        .await
        .expect_err("the first pass loses its answer");
    beat(&mut running, &[newer])
        .await
        .expect("the newer pass is answered");
    beat(&mut running, &[silent])
        .await
        .expect("the pass after it is answered");

    assert_eq!(
        sent_ids(&running),
        vec![Some(report_id(501)), Some(report_id(502)), None]
    );
}

#[tokio::test]
async fn an_unanswered_report_of_an_attempt_that_ended_is_not_sent() {
    let mut running = running().await;
    running.fixture.backend.take_calls();
    running.fixture.backend.fail(FailingMethod::Progress, 1);
    let report = reporting(&running, Some(report_of(40, "four tenths", 501)));
    let silent = reporting(&running, None);

    beat(&mut running, &[report])
        .await
        .expect_err("the first pass is not executed");
    assert!(running.held.ended(&running.attempt));
    running.held.rebind(&running.attempt);
    beat(&mut running, &[silent])
        .await
        .expect("the next pass is answered");

    assert_eq!(sent_ids(&running), vec![Some(report_id(501)), None]);
}

#[tokio::test]
async fn an_unanswered_report_is_kept_by_its_session_and_by_no_other() {
    let mut running = running().await;
    running.fixture.backend.take_calls();
    running.fixture.backend.fail(FailingMethod::Progress, 1);
    let report = reporting(&running, Some(report_of(40, "four tenths", 501)));
    let silent = reporting(&running, None);

    beat(&mut running, &[report])
        .await
        .expect_err("the first pass is not executed");
    running.held = SessionRegistrations::default();
    beat(&mut running, &[silent])
        .await
        .expect("the next pass of the next Session is answered");

    assert_eq!(sent_ids(&running), vec![Some(report_id(501)), None]);
}

#[tokio::test]
async fn a_heartbeat_entry_without_a_report_carries_none_beside_one_that_has_it() {
    let mut running = running().await;
    running.fixture.backend.take_calls();
    let other = AttemptRef {
        attempt: AttemptNumber::try_from(2).expect("two is an attempt number"),
        ..running.attempt.clone()
    };
    let entries = [
        AttemptHeartbeat {
            attempt: other.clone(),
            progress: None,
        },
        AttemptHeartbeat {
            attempt: running.attempt.clone(),
            progress: Some(report_of(7, "", 1)),
        },
    ];

    with_sessions!(&running.fixture, |sessions| {
        sessions
            .heartbeat_attempts(&running.fixture.instance, &mut running.held, &entries)
            .await
            .expect("the heartbeat is answered")
    });

    let sent = progress_entries(&running.fixture);
    assert_eq!(
        sent.iter()
            .map(|entry| {
                (
                    entry.attempt_ref.clone(),
                    entry
                        .progress
                        .as_ref()
                        .map(|reported| reported.progress.clone()),
                )
            })
            .collect::<Vec<_>>(),
        vec![
            (other, None),
            (
                running.attempt.clone(),
                Some(Progress {
                    percent: Some(7),
                    message: String::new(),
                    at: None
                })
            )
        ]
    );
}

#[tokio::test]
async fn a_heartbeat_with_no_entries_reaches_no_backend() {
    let mut running = running().await;
    running.fixture.backend.take_calls();

    let states = with_sessions!(&running.fixture, |sessions| {
        sessions
            .heartbeat_attempts(&running.fixture.instance, &mut running.held, &[])
            .await
            .expect("there is nothing to renew")
    });

    assert_eq!(states, Vec::new());
    assert_eq!(running.fixture.backend.take_calls(), Vec::new());
}

#[tokio::test]
async fn an_attempt_a_report_names_that_the_backend_finds_gone_is_answered_gone() {
    let mut running = running().await;
    running
        .fixture
        .backend
        .deregister(&running.reg_id)
        .await
        .expect("the fake forgets the registration");
    let ended = AttemptRef {
        attempt: AttemptNumber::try_from(2).expect("two is an attempt number"),
        ..running.attempt.clone()
    };

    let states = with_sessions!(&running.fixture, |sessions| {
        sessions
            .heartbeat_attempts(
                &running.fixture.instance,
                &mut running.held,
                &[AttemptHeartbeat {
                    attempt: ended.clone(),
                    progress: Some(report_of(1, "", 1)),
                }],
            )
            .await
            .expect("the heartbeat is answered")
    });

    assert_eq!(states, vec![(ended, AttemptState::Gone)]);
}

#[tokio::test]
async fn a_result_completes_the_attempt_and_frees_the_capacity_it_held() {
    let mut running = running().await;
    let response = order_payload("o-1");

    let accepted = with_sessions!(&running.fixture, |sessions| {
        sessions
            .complete(
                &running.fixture.instance,
                &mut running.held,
                &running.attempt,
                ReportedResult::Response(response),
            )
            .await
    });

    assert_eq!(accepted, Ok(()));
    let outcome = running
        .fixture
        .backend
        .attempt_of(&running.call_id)
        .and_then(|attempt| attempt.outcome)
        .expect("the attempt ended");
    assert_eq!(outcome.code, i32::from(OutcomeCode::Ok));
    assert_eq!(outcome.executed, i32::from(Executed::Yes));
    assert_eq!(
        running.held.grant_more(&running.reg_id, 4),
        Ok(Granted {
            credits: 4,
            refused: 3
        }),
        "the ended attempt gave its capacity back"
    );
}

#[tokio::test]
async fn an_unauthenticated_session_leaves_its_attempts_and_registrations_alone() {
    let running = running().await;
    let expires_at = running.fixture.instance.token.expires_at();
    running.fixture.backend.take_calls();

    let closed = running.fixture.instance.token.check(expires_at);

    assert_eq!(
        closed,
        Err(Unauthenticated::TokenExpired { expires_at }),
        "the Session is closed UNAUTHENTICATED"
    );
    assert_eq!(
        running.fixture.backend.take_calls(),
        Vec::new(),
        "nothing ends the attempts a closed Session claimed"
    );
    assert_eq!(
        running
            .fixture
            .backend
            .expiry_entry(
                ExpiryKind::AttemptLease,
                &ExpirySubject::Attempt(running.attempt.clone())
            )
            .map(|(_, due_at)| due_at),
        Some(lease_end(&running.fixture)),
        "the attempt keeps the lease that ends it if its handler never reports"
    );
    assert!(
        running
            .fixture
            .backend
            .registration(&running.reg_id)
            .is_some(),
        "the registration keeps its lease too, so a resume can re-bind it"
    );
}

/// An encoded `Order` with the id.
fn order_payload(id: &str) -> Vec<u8> {
    let revision = orders_revision(SERVED_CONTRACT, 1);
    let pool = prost_reflect::DescriptorPool::decode(revision.descriptor_set.as_ref())
        .expect("the test descriptor set decodes");
    let mut message = prost_reflect::DynamicMessage::new(
        pool.get_message_by_name(ORDER).expect("Order is declared"),
    );
    message.set_field_by_name("id", prost_reflect::Value::String(id.to_owned()));
    prost::Message::encode_to_vec(&message)
}

#[tokio::test]
async fn a_resume_the_backend_refuses_is_carried_out_for_nothing() {
    let fixture = fixture().await;
    let mut held = SessionRegistrations::default();
    fixture.backend.fail(FailingMethod::Register, 1);

    let failed = with_sessions!(&fixture, |sessions| {
        sessions
            .resume(
                &fixture.instance,
                &mut held,
                ResumeRequest {
                    registrations: vec![request(&[CREATE]), request(&[LOOKUP])],
                    in_flight: Vec::new(),
                },
            )
            .await
            .expect_err("the first registration was never written")
    });

    assert!(matches!(failed, RegisterError::Backend(_)), "{failed:?}");
    assert_eq!(
        held.count(),
        0,
        "a resume the Backend refuses leaves the Session holding nothing"
    );
}

#[tokio::test]
async fn the_now_of_a_serve_rule_is_the_wall_time_of_the_clock() {
    let backend = FakeBackend::new(backend_clock());
    backend.store_revision(orders_revision(SERVED_CONTRACT, 1));
    let latest = synced_revisions(&backend).await;
    let local = Arc::new(crate::test_support::SteppedBackClock {
        floored: Ts::try_from(LOCAL_START_MICROS + 60_000_000).expect("the test instant is valid"),
        wall: Ts::try_from(LOCAL_START_MICROS).expect("the test instant is valid"),
    });
    let clock = NodeClock::sync(local as Arc<dyn Clock>, &backend)
        .await
        .expect("the fake Backend answers its time");
    let wakes = Arc::new(QueueWakes::new(clock.local_shared()));
    let fixture = Fixture {
        backend,
        latest,
        clock,
        node_id: NodeId::generate(),
        instance: instance("session-1", "orders-app"),
        wakes,
    };
    let mut authz = config().auth.authz;
    authz.default_serve =
        ostrel_config::CelExpression::new("now == timestamp('2027-01-15T08:00:00Z')");
    let defaults =
        AuthzDefaultRules::compile(&cel_compiler(), &authz).expect("the test defaults compile");
    let cel = cel_compiler();
    let sessions = sessions(&fixture, &cel, &defaults);
    let mut held = SessionRegistrations::default();

    let registered = sessions
        .register(&fixture.instance, &mut held, request(&[CREATE]))
        .await;

    assert!(registered.is_ok(), "{registered:?}");
}

#[tokio::test]
async fn a_lease_that_would_end_beyond_backend_time_refuses_the_registration() {
    let backend = FakeBackend::new(Arc::new(ManualClock::new(
        Ts::try_from(i64::MAX).expect("the largest instant is valid"),
    )));
    backend.store_revision(orders_revision(SERVED_CONTRACT, 1));
    let latest = synced_revisions(&backend).await;
    let local = local_clock();
    let clock = NodeClock::sync(Arc::clone(&local) as Arc<dyn Clock>, &backend)
        .await
        .expect("the fake Backend answers its time");
    let wakes = Arc::new(QueueWakes::new(clock.local_shared()));
    let fixture = Fixture {
        backend,
        latest,
        clock,
        node_id: NodeId::generate(),
        instance: instance("session-1", "orders-app"),
        wakes,
    };
    let mut held = SessionRegistrations::default();

    let no_room_for_the_lease = with_sessions!(&fixture, |sessions| {
        sessions
            .register(&fixture.instance, &mut held, request(&[CREATE]))
            .await
            .expect_err("the lease ends past the largest instant")
    });
    local
        .advance(Duration::from_micros(
            u64::try_from(LOCAL_START_MICROS).expect("the test instant is positive") + 1,
        ))
        .expect("the local clock stays in range");
    let no_room_for_backend_time = with_sessions!(&fixture, |sessions| {
        sessions
            .register(&fixture.instance, &mut held, request(&[CREATE]))
            .await
            .expect_err("backend time itself is past the largest instant")
    });

    for refused in [no_room_for_the_lease, no_room_for_backend_time] {
        assert!(
            matches!(refused, RegisterError::LeaseUnrepresentable),
            "{refused:?}"
        );
    }
    assert_eq!(held.count(), 0);
}

#[tokio::test]
async fn a_result_the_node_records_is_retried_at_the_time_the_draw_of_the_node_gives() {
    use crate::test_backend::FakeCall;
    use crate::test_support::{
        A_QUARTER_SECOND, a_quarter_second_after, at_least_once, jittered_fully, retrying,
    };
    use ostrel_backend::types::Next;
    use ostrel_gateway_proto::ostrel::RetryOn;

    let mut running = running_with(fixture().await, |policy| {
        at_least_once(0)(policy);
        retrying(2, &[RetryOn::ResponderFailed])(policy);
        jittered_fully(policy);
    })
    .await;
    let retry_at = a_quarter_second_after(
        Ts::try_from(running.fixture.backend.now_micros()).expect("the test instant is valid"),
    );
    running.fixture.backend.take_calls();
    let cel = cel_compiler();
    let defaults = authz_defaults();
    let sessions = sessions(&running.fixture, &cel, &defaults).backing_off_by(A_QUARTER_SECOND);

    sessions
        .complete(
            &running.fixture.instance,
            &mut running.held,
            &running.attempt,
            ReportedResult::Cancelled,
        )
        .await
        .expect("the result is recorded");

    assert!(
        running
            .fixture
            .backend
            .take_calls()
            .iter()
            .any(|call| matches!(
                call,
                FakeCall::Complete { next, .. } if *next == Next::RetryAt(retry_at)
            ))
    );
}

#[tokio::test]
async fn a_result_the_node_recorded_wakes_its_own_parties_of_the_call_and_one_it_refused_wakes_none()
 {
    use futures_util::FutureExt as _;
    let mut running = running().await;
    let wakes = LocalCallWakes::new();
    let watching = wakes.watching(running.attempt.call_id);
    running
        .fixture
        .backend
        .script_completes(vec![crate::test_backend::CompleteReply::NotExecuted]);
    let cel = cel_compiler();
    let defaults = authz_defaults();
    let sessions = sessions(&running.fixture, &cel, &defaults).waking_locally(Arc::clone(&wakes));

    sessions
        .complete(
            &running.fixture.instance,
            &mut running.held,
            &running.attempt,
            ReportedResult::Cancelled,
        )
        .await
        .expect_err("the Backend was never written to");
    let after_the_refusal = watching.woken().now_or_never().is_some();
    sessions
        .complete(
            &running.fixture.instance,
            &mut running.held,
            &running.attempt,
            ReportedResult::Cancelled,
        )
        .await
        .expect("the result is recorded");

    assert_eq!(
        (after_the_refusal, watching.woken().now_or_never().is_some()),
        (false, true)
    );
}

#[tokio::test]
async fn a_result_the_node_could_not_record_keeps_the_capacity_its_attempt_holds() {
    let mut running = running().await;
    running
        .fixture
        .backend
        .script_completes(vec![crate::test_backend::CompleteReply::NotExecuted]);

    let refused = with_sessions!(&running.fixture, |sessions| {
        sessions
            .complete(
                &running.fixture.instance,
                &mut running.held,
                &running.attempt,
                ReportedResult::Cancelled,
            )
            .await
            .expect_err("the Backend was never written to")
    });

    assert_eq!(refused.ack(), ResultAck::DELIVER_AGAIN);
    assert_eq!(
        running.held.grant_more(&running.reg_id, 4),
        Ok(Granted {
            credits: 3,
            refused: 4
        }),
        "the attempt is still in flight, so its capacity stays held"
    );
}

#[tokio::test]
async fn a_result_the_backend_refuses_as_already_completed_ends_the_attempt_and_frees_its_capacity()
{
    let mut running = running().await;
    running
        .fixture
        .backend
        .script_completes(vec![crate::test_backend::CompleteReply::Answer(Box::new(
            ostrel_backend::types::Completion::AlreadyCompleted,
        ))]);

    let refused = with_sessions!(&running.fixture, |sessions| {
        sessions
            .complete(
                &running.fixture.instance,
                &mut running.held,
                &running.attempt,
                ReportedResult::Cancelled,
            )
            .await
            .expect_err("another result is already final")
    });

    assert_eq!(refused.ack(), ResultAck::FINAL);
    assert!(!running.held.holds_attempt(&running.attempt));
    assert_eq!(
        running.held.grant_more(&running.reg_id, 4),
        Ok(Granted {
            credits: 4,
            refused: 3
        }),
        "the attempt is over, so its capacity is free"
    );
}

#[tokio::test]
async fn a_result_for_an_attempt_the_backend_does_not_hold_ends_the_attempt_the_session_re_homed() {
    let mut running = running().await;
    let call_id = CallId::generate();
    let rebound = AttemptRef {
        call_id,
        branch: Branch::Unicast,
        attempt: AttemptNumber::FIRST,
    };
    running.held.rebind(&rebound);
    assert!(running.held.holds_attempt(&rebound));

    let refused = with_sessions!(&running.fixture, |sessions| {
        sessions
            .complete(
                &running.fixture.instance,
                &mut running.held,
                &rebound,
                ReportedResult::Cancelled,
            )
            .await
            .expect_err("no call holds the attempt")
    });

    assert!(
        matches!(refused, ResultRefused::UnknownAttempt),
        "{refused:?}"
    );
    assert!(
        !running.held.holds_attempt(&rebound),
        "the Backend says the attempt is not the Session's, so the Session stops holding it"
    );
}

#[tokio::test]
async fn a_result_the_backend_refuses_as_unknown_frees_the_capacity_an_attempt_the_session_claimed_held()
 {
    let mut running = running().await;
    let gone = AttemptRef {
        call_id: CallId::generate(),
        branch: Branch::Unicast,
        attempt: AttemptNumber::FIRST,
    };
    running
        .held
        .claimed(&running.reg_id, [gone.clone()])
        .expect("the Session holds the registration");

    let refused = with_sessions!(&running.fixture, |sessions| {
        sessions
            .complete(
                &running.fixture.instance,
                &mut running.held,
                &gone,
                ReportedResult::Cancelled,
            )
            .await
            .expect_err("the call is gone")
    });

    assert!(
        matches!(refused, ResultRefused::UnknownAttempt),
        "{refused:?}"
    );
    assert!(!running.held.holds_attempt(&gone));
    assert_eq!(
        running.held.grant_more(&running.reg_id, 4),
        Ok(Granted {
            credits: 3,
            refused: 3
        }),
        "the capacity the attempt held is free again"
    );
}

#[derive(Clone, Default)]
pub(crate) struct LogBuffer(Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for LogBuffer {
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

impl LogBuffer {
    pub(crate) fn text(&self) -> String {
        String::from_utf8(
            self.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone(),
        )
        .expect("a log is text")
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogBuffer {
    type Writer = Self;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

#[tokio::test]
async fn a_registration_that_finds_the_wake_queue_full_is_answered_and_the_request_is_logged_and_dropped()
 {
    let fixture = fixture().await;
    fixture.backend.take_calls();
    let log = LogBuffer::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(log.clone())
        .with_ansi(false)
        .finish();
    let _installed = crate::test_support::set_logger(subscriber);

    with_sessions!(&fixture, |sessions| {
        let (requests, mut queue) = wake_channel();
        let sessions = sessions.waking_waiting_calls(&config().housekeeping, requests);
        for _ in 0..WAKE_QUEUE_LEN {
            let mut held = SessionRegistrations::default();
            sessions
                .register(&fixture.instance, &mut held, request(&[CREATE]))
                .await
                .expect("the registration is accepted");
        }
        assert_eq!(
            log.text(),
            "",
            "nothing was dropped while the queue had room"
        );
        let mut held = SessionRegistrations::default();

        let beyond = sessions
            .register(&fixture.instance, &mut held, request(&[LOOKUP]))
            .await
            .expect("the registration is accepted although its wake request is dropped");

        assert_eq!(beyond.ops, vec![op(LOOKUP)]);
        assert!(
            log.text()
                .contains("were not asked to be dispatched; their reaper does"),
            "{}",
            log.text()
        );
        assert_eq!(
            sessions.serve_queued_wakes(&mut queue).await,
            WAKE_QUEUE_LEN,
            "the full queue holds what it held, and the request that did not fit is not in it"
        );
        assert!(
            listings(&fixture)
                .iter()
                .all(|filter| *filter == waiting_for(CREATE)),
            "no call of the dropped request's op was looked for"
        );
    });
}

#[tokio::test]
async fn the_wake_loop_goes_on_serving_requests_after_the_first() {
    let fixture = fixture().await;
    fixture.backend.take_calls();

    with_sessions!(&fixture, |sessions| {
        let (requests, queue) = wake_channel();
        let sessions = sessions.waking_waiting_calls(&config().housekeeping, requests.clone());
        requests
            .0
            .send(vec![op(CREATE)])
            .await
            .expect("the queue is open");
        requests
            .0
            .send(vec![op(LOOKUP)])
            .await
            .expect("the queue is open");
        let mut serving = std::pin::pin!(sessions.serve_wakes(queue));
        let mut listed = Vec::new();

        for _ in 0..YIELDS_BEFORE_GIVING_UP {
            if listed.len() >= 2 {
                break;
            }
            tokio::select! {
                biased;
                () = &mut serving => panic!("the loop ended after {} listings: a node's loop runs until it is stopped", listed.len()),
                () = tokio::task::yield_now() => listed.extend(listings(&fixture)),
            }
        }

        assert_eq!(listed, vec![waiting_for(CREATE), waiting_for(LOOKUP)]);
        requests
            .0
            .send(vec![op(CREATE)])
            .await
            .expect("the queue is open");
        for _ in 0..YIELDS_BEFORE_GIVING_UP {
            if listed.len() >= 3 {
                break;
            }
            tokio::select! {
                biased;
                () = &mut serving => panic!("the loop ended while it waits for a request"),
                () = tokio::task::yield_now() => listed.extend(listings(&fixture)),
            }
        }
        assert_eq!(
            listed[2],
            waiting_for(CREATE),
            "a request that comes later is served too"
        );
    });
}

#[cfg(feature = "test-clock")]
mod wake_observed {
    use super::*;
    use crate::armed_waits::{
        WAKE_LOOP_LABEL, WAKES_DROPPED, WAKES_REQUESTED, WAKES_SERVED, Waits,
    };

    fn tally(name: &str) -> u64 {
        Waits::process().tallies().get(name).copied().unwrap_or(0)
    }

    fn wake_loop_asleep() -> Option<bool> {
        Waits::process()
            .snapshot()
            .iter()
            .find(|(slot, _armed)| slot.label == WAKE_LOOP_LABEL)
            .map(|(_slot, armed)| armed.asleep)
    }

    #[tokio::test]
    async fn a_registration_counts_the_wake_it_asked_for_once_it_was_queued() {
        let fixture = fixture().await;
        with_sessions!(&fixture, |sessions| {
            let (requests, _queue) = wake_channel();
            let sessions = sessions.waking_waiting_calls(&config().housekeeping, requests);
            let before = tally(WAKES_REQUESTED);
            let mut held = SessionRegistrations::default();

            sessions
                .register(&fixture.instance, &mut held, request(&[CREATE]))
                .await
                .expect("the registration is accepted");

            assert_eq!(tally(WAKES_REQUESTED), before + 1);
        });
    }

    #[tokio::test]
    async fn a_wake_request_the_full_queue_refused_is_counted_as_requested_and_as_dropped() {
        let fixture = fixture().await;
        with_sessions!(&fixture, |sessions| {
            let (requests, _queue) = wake_channel();
            let sessions = sessions.waking_waiting_calls(&config().housekeeping, requests);
            let requested_before = tally(WAKES_REQUESTED);
            let dropped_before = tally(WAKES_DROPPED);
            for _ in 0..=WAKE_QUEUE_LEN {
                let mut held = SessionRegistrations::default();
                sessions
                    .register(&fixture.instance, &mut held, request(&[CREATE]))
                    .await
                    .expect("the registration is accepted");
            }

            assert_eq!(
                tally(WAKES_REQUESTED),
                requested_before + u64::try_from(WAKE_QUEUE_LEN).unwrap() + 1
            );
            assert_eq!(tally(WAKES_DROPPED), dropped_before + 1);
        });
    }

    #[tokio::test]
    async fn a_request_still_in_flight_is_counted_before_it_is_queued() {
        let (_requests, mut queue) = wake_channel();
        let before = tally(WAKES_REQUESTED);

        WakeRequests::count_request();

        assert_eq!(tally(WAKES_REQUESTED), before + 1);
        assert!(
            matches!(queue.0.try_recv(), Err(mpsc::error::TryRecvError::Empty)),
            "counting a request queues nothing"
        );
    }

    #[tokio::test]
    async fn a_request_is_already_counted_when_it_reaches_the_queue() {
        let before = tally(WAKES_REQUESTED);
        let mut counted_at_the_queue = None;

        WakeRequests::ask_with(vec![op(CREATE)], |_ops| {
            counted_at_the_queue = Some(tally(WAKES_REQUESTED) - before);
            Ok::<(), String>(())
        });

        assert_eq!(counted_at_the_queue, Some(1));
        assert_eq!(tally(WAKES_REQUESTED) - before, 1, "counted once");
    }

    #[tokio::test]
    async fn a_request_the_queue_refuses_is_already_counted_at_the_queue_and_counted_as_dropped() {
        let (requested_before, dropped_before) = (tally(WAKES_REQUESTED), tally(WAKES_DROPPED));
        let mut counted_at_the_queue = None;

        WakeRequests::ask_with(vec![op(CREATE)], |_ops| {
            counted_at_the_queue = Some(tally(WAKES_REQUESTED) - requested_before);
            Err("the queue is full")
        });

        assert_eq!(counted_at_the_queue, Some(1));
        assert_eq!(
            (
                tally(WAKES_REQUESTED) - requested_before,
                tally(WAKES_DROPPED) - dropped_before
            ),
            (1, 1)
        );
    }

    #[tokio::test]
    async fn a_request_in_flight_keeps_the_served_and_dropped_below_the_requested() {
        let fixture = fixture().await;
        with_sessions!(&fixture, |sessions| {
            let (requests, mut queue) = wake_channel();
            let sessions = sessions.waking_waiting_calls(&config().housekeeping, requests.clone());
            let requested_before = tally(WAKES_REQUESTED);
            let settled_before = tally(WAKES_SERVED) + tally(WAKES_DROPPED);
            WakeRequests::count_request();
            let mut held = SessionRegistrations::default();
            sessions
                .register(&fixture.instance, &mut held, request(&[CREATE]))
                .await
                .expect("the registration is accepted");

            assert_eq!(sessions.serve_queued_wakes(&mut queue).await, 1);
            let while_in_flight = (
                tally(WAKES_REQUESTED) - requested_before,
                tally(WAKES_SERVED) + tally(WAKES_DROPPED) - settled_before,
            );
            requests
                .0
                .try_send(vec![op(CREATE)])
                .expect("the queue has room");
            assert_eq!(sessions.serve_queued_wakes(&mut queue).await, 1);

            assert_eq!(
                while_in_flight,
                (2, 1),
                "the registration was answered and its request served while the other is in flight"
            );
            assert_eq!(
                (
                    tally(WAKES_REQUESTED) - requested_before,
                    tally(WAKES_SERVED) + tally(WAKES_DROPPED) - settled_before
                ),
                (2, 2),
                "the request in flight is settled once it was queued and served"
            );
        });
    }

    #[tokio::test]
    async fn the_wake_loop_sleeps_while_no_request_waits_and_counts_each_one_it_served() {
        let fixture = fixture().await;
        with_sessions!(&fixture, |sessions| {
            let (requests, queue) = wake_channel();
            let sessions = sessions.waking_waiting_calls(&config().housekeeping, requests.clone());
            let served_before = tally(WAKES_SERVED);
            requests
                .0
                .send(vec![op(CREATE)])
                .await
                .expect("the queue is open");
            requests
                .0
                .send(vec![op(LOOKUP)])
                .await
                .expect("the queue is open");
            let mut serving = std::pin::pin!(sessions.serve_wakes(queue));

            for _ in 0..YIELDS_BEFORE_GIVING_UP {
                if tally(WAKES_SERVED) >= served_before + 2 && wake_loop_asleep() == Some(true) {
                    break;
                }
                tokio::select! {
                    biased;
                    () = &mut serving => panic!("the wake loop ended"),
                    () = tokio::task::yield_now() => {}
                }
            }

            assert_eq!(tally(WAKES_SERVED), served_before + 2);
            assert_eq!(wake_loop_asleep(), Some(true));
        });
    }

    #[tokio::test]
    async fn the_wake_loop_is_awake_while_it_serves_a_request() {
        let fixture = fixture().await;
        with_sessions!(&fixture, |sessions| {
            let (requests, queue) = wake_channel();
            let sessions = sessions.waking_waiting_calls(&config().housekeeping, requests.clone());
            let mut serving = std::pin::pin!(sessions.serve_wakes(queue));
            for _ in 0..YIELDS_BEFORE_GIVING_UP {
                if wake_loop_asleep() == Some(true) {
                    break;
                }
                tokio::select! {
                    biased;
                    () = &mut serving => panic!("the wake loop ended"),
                    () = tokio::task::yield_now() => {}
                }
            }
            assert_eq!(
                wake_loop_asleep(),
                Some(true),
                "it waits for the first request"
            );

            requests
                .0
                .send(vec![op(CREATE)])
                .await
                .expect("the queue is open");

            assert_eq!(
                wake_loop_asleep(),
                Some(false),
                "a request in the queue has woken it, though it has not run yet"
            );
        });
    }
}

fn stopped(running: &Running) -> crate::stop_notices::StopNotice {
    crate::stop_notices::StopNotice {
        attempt: running.attempt.clone(),
        reason: "CANCEL".to_owned(),
    }
}

async fn cancel_the_call(running: &Running) {
    running
        .fixture
        .backend
        .cancel(
            ostrel_backend::types::CallSelector::CallId(running.call_id),
            ostrel_backend::types::CancelRequest {
                reason: "changed my mind".to_owned(),
                by: "orders-app".to_owned(),
            },
        )
        .await
        .expect("the cancel is carried out");
}

#[tokio::test]
async fn a_stop_of_an_attempt_the_session_holds_is_reported_with_the_backends_reason() {
    let mut running = running().await;
    cancel_the_call(&running).await;
    let notice = stopped(&running);

    let told = with_sessions!(&running.fixture, |sessions| {
        sessions
            .stopped_attempt(
                &running.fixture.instance,
                &mut running.held,
                &notice.attempt,
            )
            .await
            .expect("the attempt is read")
    });

    assert_eq!(
        told,
        Some((
            running.attempt.clone(),
            AttemptState::CancelRequested {
                reason: "changed my mind".to_owned()
            }
        ))
    );
}

async fn deregistered(running: &mut Running) {
    with_sessions!(&running.fixture, |sessions| {
        sessions
            .deregister(&mut running.held, &running.reg_id)
            .await
            .expect("the registration is removed");
    });
}

#[tokio::test]
async fn a_result_for_an_attempt_whose_registration_was_deregistered_is_still_accepted() {
    let mut running = running().await;
    deregistered(&mut running).await;

    let accepted = with_sessions!(&running.fixture, |sessions| {
        sessions
            .complete(
                &running.fixture.instance,
                &mut running.held,
                &running.attempt,
                ReportedResult::Response(order_payload("o-1")),
            )
            .await
    });

    assert_eq!(accepted, Ok(()));
    let outcome = running
        .fixture
        .backend
        .attempt_of(&running.call_id)
        .and_then(|attempt| attempt.outcome)
        .expect("the attempt ended");
    assert_eq!(outcome.code, i32::from(OutcomeCode::Ok));
}

#[tokio::test]
async fn a_heartbeat_renews_an_attempt_whose_registration_was_deregistered_and_the_session_keeps_holding_it()
 {
    let mut running = running().await;
    deregistered(&mut running).await;
    assert!(
        running.held.holds_attempt(&running.attempt),
        "the Session still runs the attempt"
    );

    let states = with_sessions!(&running.fixture, |sessions| {
        sessions
            .heartbeat_attempts(
                &running.fixture.instance,
                &mut running.held,
                &[AttemptHeartbeat {
                    attempt: running.attempt.clone(),
                    progress: None,
                }],
            )
            .await
            .expect("the heartbeat is answered")
    });

    assert_eq!(
        states,
        vec![(running.attempt.clone(), AttemptState::Running)]
    );
    assert!(running.held.holds_attempt(&running.attempt));
    let record = running
        .fixture
        .backend
        .attempt_of(&running.call_id)
        .expect("the attempt is claimed");
    assert_eq!(record.lease_expires_at, lease_end(&running.fixture));
}

async fn told_of_the_stop(running: &mut Running) -> Option<(AttemptRef, AttemptState)> {
    let attempt = running.attempt.clone();
    with_sessions!(&running.fixture, |sessions| {
        sessions
            .stopped_attempt(&running.fixture.instance, &mut running.held, &attempt)
            .await
            .expect("the attempt is read")
    })
}

fn cancel_requested(running: &Running) -> (AttemptRef, AttemptState) {
    (
        running.attempt.clone(),
        AttemptState::CancelRequested {
            reason: "changed my mind".to_owned(),
        },
    )
}

#[tokio::test]
async fn a_stop_of_an_attempt_whose_registration_was_deregistered_before_the_stop_is_told_at_once()
{
    let mut running = running().await;
    deregistered(&mut running).await;
    cancel_the_call(&running).await;

    let told = told_of_the_stop(&mut running).await;

    assert_eq!(told, Some(cancel_requested(&running)));
}

#[tokio::test]
async fn a_stop_told_before_its_registration_was_deregistered_is_told_again_only_by_a_new_notice() {
    let mut running = running().await;
    cancel_the_call(&running).await;
    let before = told_of_the_stop(&mut running).await;
    deregistered(&mut running).await;
    running.fixture.backend.take_calls();

    assert_eq!(before, Some(cancel_requested(&running)));
    assert!(
        running.held.holds_attempt(&running.attempt),
        "the deregistration does not release the attempt"
    );
    assert_eq!(
        running.fixture.backend.take_calls(),
        Vec::new(),
        "the deregistration alone reads and tells nothing more"
    );
}

#[tokio::test]
async fn a_result_after_the_deregistration_releases_the_attempt_from_the_hold_once() {
    let mut running = running().await;
    deregistered(&mut running).await;

    let accepted = with_sessions!(&running.fixture, |sessions| {
        sessions
            .complete(
                &running.fixture.instance,
                &mut running.held,
                &running.attempt,
                ReportedResult::Response(order_payload("o-1")),
            )
            .await
    });

    assert_eq!(accepted, Ok(()));
    assert!(!running.held.holds_attempt(&running.attempt));
    assert!(
        !running.held.ended(&running.attempt),
        "the attempt left the hold once"
    );
}

#[tokio::test]
async fn an_attempt_that_ended_after_the_deregistration_is_told_gone_and_released_once() {
    let mut running = running().await;
    deregistered(&mut running).await;
    running.fixture.backend.lose_record(running.call_id);

    let told = told_of_the_stop(&mut running).await;

    assert_eq!(told, Some((running.attempt.clone(), AttemptState::Gone)));
    assert!(!running.held.holds_attempt(&running.attempt));
    assert!(!running.held.ended(&running.attempt));
}

#[tokio::test]
async fn the_credits_of_a_deregistered_registration_are_not_advertised_or_granted_by_its_surviving_attempt()
 {
    let mut running = running().await;
    deregistered(&mut running).await;

    let ended = running.held.ended(&running.attempt);

    assert!(ended);
    assert_eq!(running.held.renewals(), Vec::new());
    assert_eq!(
        running.held.grant_more(&running.reg_id, 1),
        Err(UnknownRegistration {
            reg_id: running.reg_id
        })
    );
}

#[tokio::test]
async fn a_stop_of_an_attempt_another_session_holds_reads_nothing_and_tells_nothing() {
    let running = running().await;
    cancel_the_call(&running).await;
    let mut elsewhere = SessionRegistrations::default();
    running.fixture.backend.take_calls();

    let told = with_sessions!(&running.fixture, |sessions| {
        sessions
            .stopped_attempt(&running.fixture.instance, &mut elsewhere, &running.attempt)
            .await
            .expect("an attempt that is not held is ignored")
    });

    assert_eq!(told, None);
    assert_eq!(running.fixture.backend.take_calls(), Vec::new());
}

#[tokio::test]
async fn a_stop_notice_for_an_attempt_the_backend_finds_running_tells_nothing() {
    let mut running = running().await;

    let told = with_sessions!(&running.fixture, |sessions| {
        sessions
            .stopped_attempt(
                &running.fixture.instance,
                &mut running.held,
                &running.attempt,
            )
            .await
            .expect("the attempt is read")
    });

    assert_eq!(told, None);
}

#[tokio::test]
async fn a_stop_of_an_attempt_that_already_ended_tells_the_session_it_is_gone_and_frees_its_capacity()
 {
    let mut running = running().await;
    let gone = AttemptRef {
        call_id: CallId::generate(),
        branch: Branch::Unicast,
        attempt: AttemptNumber::FIRST,
    };
    running
        .held
        .claimed(&running.reg_id, [gone.clone()])
        .expect("the Session holds the registration");

    let told = with_sessions!(&running.fixture, |sessions| {
        sessions
            .stopped_attempt(&running.fixture.instance, &mut running.held, &gone)
            .await
            .expect("the attempt is read")
    });

    assert_eq!(told, Some((gone.clone(), AttemptState::Gone)));
    assert!(!running.held.holds_attempt(&gone));
}

#[tokio::test]
async fn a_stop_the_backend_could_not_be_asked_about_is_reported_as_its_error() {
    let mut running = running().await;
    cancel_the_call(&running).await;
    running.fixture.backend.fail(FailingMethod::Call, 1);

    let refused = with_sessions!(&running.fixture, |sessions| {
        sessions
            .stopped_attempt(
                &running.fixture.instance,
                &mut running.held,
                &running.attempt,
            )
            .await
            .expect_err("the Backend refused the read")
    });

    assert!(
        matches!(refused, BackendError::NotExecuted { .. }),
        "{refused:?}"
    );
    assert!(running.held.holds_attempt(&running.attempt));
}

#[tokio::test]
async fn a_resumed_attempt_is_told_its_stop_at_once() {
    let running = running().await;
    let reconnected = instance("session-2", "orders-app");
    let mut resumed_held = SessionRegistrations::default();
    with_sessions!(&running.fixture, |sessions| {
        sessions
            .resume(
                &reconnected,
                &mut resumed_held,
                ResumeRequest {
                    registrations: Vec::new(),
                    in_flight: vec![running.attempt.clone()],
                },
            )
            .await
            .expect("the resume is carried out");
    });
    cancel_the_call(&running).await;

    let told = with_sessions!(&running.fixture, |sessions| {
        sessions
            .stopped_attempt(&reconnected, &mut resumed_held, &running.attempt)
            .await
            .expect("the attempt is read")
    });

    assert_eq!(
        told,
        Some((
            running.attempt.clone(),
            AttemptState::CancelRequested {
                reason: "changed my mind".to_owned()
            }
        ))
    );
}

#[tokio::test]
async fn an_attempt_a_heartbeat_reports_running_is_held_by_the_session_that_reports_it() {
    let running = running().await;
    let reconnected = instance("session-2", "orders-app");
    let mut reporting = SessionRegistrations::default();

    with_sessions!(&running.fixture, |sessions| {
        sessions
            .rebind_attempts(
                &reconnected,
                &mut reporting,
                std::slice::from_ref(&running.attempt),
            )
            .await
            .expect("the heartbeat is answered");
    });

    assert!(reporting.holds_attempt(&running.attempt));
}

#[tokio::test]
async fn an_attempt_a_resume_reports_gone_is_not_held() {
    let running = running().await;
    let reconnected = instance("session-2", "orders-app");
    let mut resumed_held = SessionRegistrations::default();
    let gone = AttemptRef {
        call_id: CallId::generate(),
        branch: Branch::Unicast,
        attempt: AttemptNumber::FIRST,
    };

    with_sessions!(&running.fixture, |sessions| {
        sessions
            .resume(
                &reconnected,
                &mut resumed_held,
                ResumeRequest {
                    registrations: Vec::new(),
                    in_flight: vec![gone.clone()],
                },
            )
            .await
            .expect("the resume is carried out");
    });
    running.fixture.backend.take_calls();
    let told = with_sessions!(&running.fixture, |sessions| {
        sessions
            .stopped_attempt(&reconnected, &mut resumed_held, &gone)
            .await
            .expect("an attempt that is not held is ignored")
    });

    assert!(!resumed_held.holds_attempt(&gone));
    assert_eq!(told, None);
    assert_eq!(running.fixture.backend.take_calls(), Vec::new());
}

#[tokio::test]
async fn a_resumed_session_is_never_told_the_stop_of_an_attempt_it_did_not_resume() {
    let running = running().await;
    let reconnected = instance("session-2", "orders-app");
    let mut resumed_held = SessionRegistrations::default();
    with_sessions!(&running.fixture, |sessions| {
        sessions
            .resume(
                &reconnected,
                &mut resumed_held,
                ResumeRequest {
                    registrations: Vec::new(),
                    in_flight: Vec::new(),
                },
            )
            .await
            .expect("the resume is carried out");
    });
    cancel_the_call(&running).await;
    running.fixture.backend.take_calls();

    let told = with_sessions!(&running.fixture, |sessions| {
        sessions
            .stopped_attempt(&reconnected, &mut resumed_held, &running.attempt)
            .await
            .expect("an attempt that is not held is ignored")
    });

    assert_eq!(told, None);
    assert_eq!(running.fixture.backend.take_calls(), Vec::new());
}

#[tokio::test]
async fn an_attempt_rebound_and_claimed_by_the_same_session_ends_once() {
    let mut running = running().await;

    with_sessions!(&running.fixture, |sessions| {
        sessions
            .rebind_attempts(
                &running.fixture.instance,
                &mut running.held,
                std::slice::from_ref(&running.attempt),
            )
            .await
            .expect("the heartbeat is answered");
    });

    assert!(running.held.ended(&running.attempt));
    assert!(!running.held.holds_attempt(&running.attempt));
}

#[tokio::test]
async fn delivering_a_stop_notice_renews_no_lease_and_reports_no_heartbeat() {
    let backend_time = backend_clock();
    let mut running = running_on(fixture_on(Arc::clone(&backend_time)).await).await;
    cancel_the_call(&running).await;
    let lease_before = running
        .fixture
        .backend
        .attempt_of(&running.call_id)
        .expect("the attempt is claimed")
        .lease_expires_at;
    backend_time
        .advance(Duration::from_secs(5))
        .expect("the test clock stays in range");
    running.fixture.backend.take_calls();

    let told = with_sessions!(&running.fixture, |sessions| {
        sessions
            .stopped_attempt(
                &running.fixture.instance,
                &mut running.held,
                &running.attempt,
            )
            .await
            .expect("the attempt is read")
    });

    assert_eq!(
        told,
        Some((
            running.attempt.clone(),
            AttemptState::CancelRequested {
                reason: "changed my mind".to_owned()
            }
        ))
    );
    let record = running
        .fixture
        .backend
        .attempt_of(&running.call_id)
        .expect("the attempt is claimed");
    assert_eq!(record.lease_expires_at, lease_before);
    assert!(
        !running
            .fixture
            .backend
            .take_calls()
            .iter()
            .any(|call| matches!(call, FakeCall::Progress(_))),
        "a notice reports nothing to the Backend"
    );
}

#[tokio::test]
async fn a_stop_of_an_attempt_another_session_took_over_tells_nothing() {
    let mut running = running().await;
    let other = instance("session-2", "orders-app");
    let mut taking_over = SessionRegistrations::default();
    with_sessions!(&running.fixture, |sessions| {
        sessions
            .rebind_attempts(
                &other,
                &mut taking_over,
                std::slice::from_ref(&running.attempt),
            )
            .await
            .expect("the heartbeat is answered");
    });
    cancel_the_call(&running).await;

    let told = with_sessions!(&running.fixture, |sessions| {
        sessions
            .stopped_attempt(
                &running.fixture.instance,
                &mut running.held,
                &running.attempt,
            )
            .await
            .expect("the attempt is read")
    });

    assert_eq!(told, None);
    assert_eq!(
        running
            .fixture
            .backend
            .attempt_of(&running.call_id)
            .expect("the attempt is claimed")
            .session_id,
        other.session_id
    );
}

#[tokio::test]
async fn a_stop_notice_lost_in_a_gap_changes_only_latency_because_the_heartbeat_still_says_cancel_requested()
 {
    let mut running = running().await;
    let mut notices = running
        .fixture
        .backend
        .subscribe(&[ostrel_backend::types::Channel::Node(
            running.fixture.node_id,
        )])
        .await
        .expect("the fake subscribes");
    let overflow = ostrel_backend::types::INBOX_CAPACITY + 1;
    cancel_the_call(&running).await;
    for _ in 0..overflow {
        running
            .fixture
            .backend
            .notify(
                ostrel_backend::types::Channel::Node(running.fixture.node_id),
                ostrel_backend::types::Event::CancelAttempt {
                    attempt: AttemptRef {
                        call_id: CallId::generate(),
                        branch: Branch::Unicast,
                        attempt: AttemptNumber::FIRST,
                    },
                    reason: "another call".to_owned(),
                },
            )
            .await
            .expect("the fake publishes");
    }
    let mut delivered = Vec::new();
    while delivered.len() < ostrel_backend::types::INBOX_CAPACITY {
        delivered.push(crate::test_support::next_event(&mut notices).await);
    }

    let states = with_sessions!(&running.fixture, |sessions| {
        sessions
            .rebind_attempts(
                &running.fixture.instance,
                &mut running.held,
                std::slice::from_ref(&running.attempt),
            )
            .await
            .expect("the heartbeat is answered")
    });

    assert!(
        delivered.iter().all(|event| !matches!(
            event,
            Some(ostrel_backend::types::Event::CancelAttempt { attempt, .. }) if *attempt == running.attempt
        )),
        "the notice of the cancel fell out of the bounded inbox"
    );
    assert_eq!(
        states,
        vec![(
            running.attempt.clone(),
            AttemptState::CancelRequested {
                reason: "changed my mind".to_owned()
            }
        )]
    );
}

/// The orders contract of the test Backend, whose `Create` answers a `Receipt` where `SERVED_CONTRACT` answers
/// an `Order`.
fn receipts() -> String {
    SERVED_CONTRACT
        .replace(
            "rpc Create(CreateOrder) returns (Order)",
            "rpc Create(CreateOrder) returns (Receipt)",
        )
        .replace(
            "message Order {",
            "message Receipt { string id = 1; }\nmessage Order {",
        )
}

fn revision_number(number: u32) -> RevisionNumber {
    RevisionNumber::try_from(number).expect("a test revision number")
}

async fn types_of(fixture: &Fixture, op_id: &str, revision: u32) -> (String, String) {
    with_sessions!(fixture, |sessions| {
        let types = sessions
            .invocation_types(&op(op_id), revision_number(revision))
            .await;
        (types.request, types.response)
    })
}

#[tokio::test]
async fn an_invocation_of_the_latest_revision_carries_the_request_and_response_types_of_its_op() {
    let fixture = fixture().await;

    assert_eq!(
        types_of(&fixture, CREATE, 1).await,
        (
            "acme.orders.v1.CreateOrder".to_owned(),
            "acme.orders.v1.Order".to_owned()
        )
    );
}

#[tokio::test]
async fn an_invocation_of_an_older_revision_carries_the_types_of_that_revision_and_not_the_latest()
{
    let fixture = fixture().await;
    fixture
        .backend
        .store_revision(orders_revision(&receipts(), 2));
    fixture
        .latest
        .sync(&fixture.backend)
        .await
        .expect("the fake Backend lists contracts");

    assert_eq!(
        types_of(&fixture, CREATE, 1).await,
        (
            "acme.orders.v1.CreateOrder".to_owned(),
            "acme.orders.v1.Order".to_owned()
        ),
        "the call was admitted under revision 1"
    );
    assert_eq!(
        types_of(&fixture, CREATE, 2).await,
        (
            "acme.orders.v1.CreateOrder".to_owned(),
            "acme.orders.v1.Receipt".to_owned()
        ),
        "a call admitted under the latest revision"
    );
}

#[tokio::test]
async fn an_older_revision_is_read_from_the_backend_once_however_many_invocations_name_it() {
    let fixture = fixture().await;
    fixture
        .backend
        .store_revision(orders_revision(&receipts(), 2));
    fixture
        .latest
        .sync(&fixture.backend)
        .await
        .expect("the fake Backend lists contracts");
    fixture.backend.take_calls();

    for _invocation in 0..3 {
        types_of(&fixture, CREATE, 1).await;
    }

    let reads = fixture
        .backend
        .take_calls()
        .into_iter()
        .filter(|call| matches!(call, FakeCall::Revision { .. }))
        .count();
    assert_eq!(reads, 1);
}

#[tokio::test]
async fn an_invocation_of_the_latest_revision_costs_no_backend_read() {
    let fixture = fixture().await;
    fixture.backend.take_calls();

    types_of(&fixture, CREATE, 1).await;

    assert_eq!(fixture.backend.take_calls(), Vec::new());
}

fn revision_reads(fixture: &Fixture) -> usize {
    fixture
        .backend
        .take_calls()
        .into_iter()
        .filter(|call| matches!(call, FakeCall::Revision { .. }))
        .count()
}

/// A node whose latest revision is 2, for the call admitted under revision 1.
async fn fixture_of_two_revisions() -> Fixture {
    let fixture = fixture().await;
    fixture
        .backend
        .store_revision(orders_revision(&receipts(), 2));
    fixture
        .latest
        .sync(&fixture.backend)
        .await
        .expect("the fake Backend lists contracts");
    fixture
}

#[tokio::test]
async fn an_older_revision_the_backend_no_longer_holds_carries_no_types_and_is_read_once() {
    let fixture = fixture_of_two_revisions().await;
    fixture.backend.forget_revision(
        &"acme.orders.v1".parse().expect("a package"),
        revision_number(1),
    );
    fixture.backend.take_calls();

    let mut types = Vec::new();
    for _invocation in 0..3 {
        types.push(types_of(&fixture, CREATE, 1).await);
    }

    assert_eq!(types, vec![(String::new(), String::new()); 3]);
    assert_eq!(revision_reads(&fixture), 1);
}

#[tokio::test]
async fn a_revision_the_node_does_not_know_yet_and_the_backend_does_not_hold_carries_no_types() {
    let fixture = fixture().await;

    assert_eq!(
        types_of(&fixture, CREATE, 7).await,
        (String::new(), String::new())
    );
}

#[tokio::test]
async fn an_older_revision_that_does_not_load_carries_no_types_and_is_read_once() {
    let fixture = fixture_of_two_revisions().await;
    fixture.backend.corrupt_revision(
        &"acme.orders.v1".parse().expect("a package"),
        revision_number(1),
    );
    fixture.backend.take_calls();

    let mut types = Vec::new();
    for _invocation in 0..3 {
        types.push(types_of(&fixture, CREATE, 1).await);
    }

    assert_eq!(types, vec![(String::new(), String::new()); 3]);
    assert_eq!(revision_reads(&fixture), 1);
}

#[tokio::test]
async fn an_invocation_of_an_op_its_revision_does_not_have_carries_no_types() {
    let fixture = fixture().await;

    assert_eq!(
        types_of(&fixture, "acme.orders.v1.Orders/Gone", 1).await,
        (String::new(), String::new())
    );
}

#[tokio::test]
async fn an_invocation_of_an_op_that_is_invalid_carries_no_types() {
    let fixture = fixture().await;

    assert_eq!(
        types_of(&fixture, "acme.orders.v1.Orders/Slow", 1).await,
        (String::new(), String::new())
    );
}

#[tokio::test]
async fn an_invocation_of_a_contract_the_node_does_not_hold_carries_no_types() {
    let fixture = fixture().await;

    assert_eq!(
        types_of(&fixture, "acme.billing.v1.Invoices/Issue", 1).await,
        (String::new(), String::new())
    );
}

#[tokio::test]
async fn an_older_revision_the_backend_could_not_be_read_for_carries_no_types() {
    let fixture = fixture().await;
    fixture
        .backend
        .store_revision(orders_revision(&receipts(), 2));
    fixture
        .latest
        .sync(&fixture.backend)
        .await
        .expect("the fake Backend lists contracts");
    fixture.backend.fail(FailingMethod::Revision, 1);

    assert_eq!(
        types_of(&fixture, CREATE, 1).await,
        (String::new(), String::new())
    );
    assert_eq!(
        types_of(&fixture, CREATE, 1).await,
        (
            "acme.orders.v1.CreateOrder".to_owned(),
            "acme.orders.v1.Order".to_owned()
        ),
        "the failed read is not remembered"
    );
}

mod queue_wakes {
    use ostrel_backend::types::{Channel, Event, QueueGroup};

    use super::*;
    use crate::test_support::Watchdog;

    const FIRST: &str = "r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01";
    const SECOND: &str = "r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e02";
    const THIRD: &str = "r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e03";

    /// The bound after which a registration that never answers fails its test with what it saw, on paused
    /// time: nothing waits on it, so it is only ever reached by a registration that hangs.
    const REGISTER_BOUND: Duration = Duration::from_secs(60);

    async fn notifying_fixture() -> Fixture {
        let fixture = fixture().await;
        fixture.backend.notifying();
        fixture
    }

    fn named(reg_id: &str, group: &str, ops: &[&str]) -> RegistrationRequest {
        RegistrationRequest {
            reg_id: Some(reg_id.to_owned()),
            group: group.to_owned(),
            ..request(ops)
        }
    }

    fn reg(text: &str) -> RegId {
        text.parse().expect("the test registration id is valid")
    }

    fn queue_of(operation: &str, group: &QueueGroup) -> Channel {
        Channel::Queue {
            op: op(operation),
            group: group.clone(),
        }
    }

    fn eu() -> QueueGroup {
        QueueGroup::Group("eu".parse().expect("eu is a group name"))
    }

    fn us() -> QueueGroup {
        QueueGroup::Group("us".parse().expect("us is a group name"))
    }

    async fn enqueue(fixture: &Fixture, operation: &str, group: QueueGroup) {
        fixture
            .backend
            .notify(
                queue_of(operation, &group),
                Event::Enqueued {
                    op: op(operation),
                    group,
                },
            )
            .await
            .expect("the fake publishes on a queue channel");
        pump(fixture);
    }

    /// Lets the node's wake loop read what the Backend delivered and subscribe again to what it ended, until it
    /// has nothing left to do without time passing.
    async fn serve_until_quiet(fixture: &Fixture) {
        tokio::select! {
            biased;
            () = fixture.wakes.serve(&fixture.backend) => {}
            () = async {
                for _ in 0..50 {
                    tokio::task::yield_now().await;
                }
            } => {}
        }
    }

    /// What the node's pump does: reads the notifications the Backend delivered and wakes the registrations.
    fn pump(fixture: &Fixture) {
        fixture
            .wakes
            .dispatch_ready(&mut std::task::Context::from_waker(
                futures_util::task::noop_waker_ref(),
            ));
    }

    /// Registers each, and then does what the Session does as soon as its registrations are answered: asks the
    /// Backend for the subscription of each registration once.
    async fn register_all(
        fixture: &Fixture,
        held: &mut SessionRegistrations,
        requests: &[(&str, &str, &[&str])],
    ) {
        let _bounded = Watchdog::watch("the registration of a test");
        let registering = async {
            with_sessions!(fixture, |sessions| {
                for (reg_id, group, ops) in requests {
                    sessions
                        .register(&fixture.instance, held, named(reg_id, group, ops))
                        .await
                        .expect("the registration is accepted");
                }
            });
            reopen_once(fixture, held).await;
        };
        tokio::time::timeout(REGISTER_BOUND, registering)
            .await
            .expect("the registrations were answered within the bound");
    }

    /// The registration a notification already published wakes, or `None` when the notifications read so far
    /// wake none. The fake delivers a notification to its subscribers before `notify` returns, so a wake that
    /// was owed is ready at once and a negative is read only after the opposite had its chance.
    fn woken(held: &mut SessionRegistrations) -> Option<RegId> {
        use futures_util::FutureExt as _;

        held.next_wake().now_or_never()
    }

    async fn claim_once(fixture: &Fixture, held: &mut SessionRegistrations, reg_id: &str) {
        with_sessions!(fixture, |sessions| {
            sessions
                .claim(&fixture.instance, held, &reg(reg_id))
                .await
                .expect("the claim is answered");
        });
    }

    fn subscribes(fixture: &Fixture) -> usize {
        fixture
            .backend
            .take_calls()
            .into_iter()
            .filter(|call| matches!(call, FakeCall::Subscribe(_)))
            .count()
    }

    #[tokio::test(start_paused = true)]
    async fn a_call_queued_for_the_registrations_group_wakes_it() {
        let fixture = notifying_fixture().await;
        let mut held = SessionRegistrations::default();
        register_all(&fixture, &mut held, &[(FIRST, "eu", &[CREATE])]).await;
        held.grant_more(&reg(FIRST), 1)
            .expect("the Session holds it");

        enqueue(&fixture, CREATE, eu()).await;

        assert_eq!(woken(&mut held), Some(reg(FIRST)));
    }

    #[tokio::test(start_paused = true)]
    async fn a_registration_the_session_registers_again_is_still_woken() {
        let fixture = notifying_fixture().await;
        let mut held = SessionRegistrations::default();
        register_all(&fixture, &mut held, &[(FIRST, "eu", &[CREATE])]).await;
        register_all(&fixture, &mut held, &[(FIRST, "eu", &[CREATE])]).await;
        held.grant_more(&reg(FIRST), 1)
            .expect("the Session holds it");

        enqueue(&fixture, CREATE, eu()).await;

        assert_eq!(woken(&mut held), Some(reg(FIRST)));
    }

    #[tokio::test(start_paused = true)]
    async fn a_registration_resumed_by_a_new_session_of_the_node_is_woken_when_the_old_session_ends()
     {
        let fixture = notifying_fixture().await;
        let mut old = SessionRegistrations::default();
        register_all(&fixture, &mut old, &[(FIRST, "eu", &[CREATE])]).await;
        let mut resumed = SessionRegistrations::default();
        register_all(&fixture, &mut resumed, &[(FIRST, "eu", &[CREATE])]).await;
        resumed
            .grant_more(&reg(FIRST), 1)
            .expect("the Session holds it");

        drop(old);
        enqueue(&fixture, CREATE, eu()).await;

        assert_eq!(woken(&mut resumed), Some(reg(FIRST)));
    }

    #[tokio::test(start_paused = true)]
    async fn a_register_another_client_had_refused_leaves_the_owner_woken() {
        let fixture = notifying_fixture().await;
        let mut owner = SessionRegistrations::default();
        register_all(&fixture, &mut owner, &[(FIRST, "eu", &[CREATE])]).await;
        owner
            .grant_more(&reg(FIRST), 1)
            .expect("the Session holds it");
        let mut stranger_held = SessionRegistrations::default();

        let refused = with_sessions_any_client_serves!(&fixture, |sessions| {
            sessions
                .register(
                    &stranger(),
                    &mut stranger_held,
                    named(FIRST, "eu", &[CREATE]),
                )
                .await
                .expect_err("the reg_id belongs to another client")
        });
        drop(stranger_held);
        enqueue(&fixture, CREATE, eu()).await;

        assert!(
            matches!(
                &refused,
                RegisterError::Refused(RegisterRefused::RegIdTaken { reg_id })
                    if *reg_id == reg(FIRST)
            ),
            "{refused:?}"
        );
        assert_eq!(woken(&mut owner), Some(reg(FIRST)));
    }

    #[tokio::test(start_paused = true)]
    async fn a_call_queued_for_no_group_yet_wakes_the_registrations_that_may_claim_it() {
        let fixture = notifying_fixture().await;
        let mut held = SessionRegistrations::default();
        register_all(&fixture, &mut held, &[(FIRST, "eu", &[CREATE])]).await;
        held.grant_more(&reg(FIRST), 1)
            .expect("the Session holds it");

        enqueue(&fixture, CREATE, QueueGroup::Unassigned).await;

        assert_eq!(woken(&mut held), Some(reg(FIRST)));
    }

    #[tokio::test(start_paused = true)]
    async fn a_call_queued_for_another_op_wakes_only_the_registration_of_that_op() {
        let fixture = notifying_fixture().await;
        let mut held = SessionRegistrations::default();
        register_all(
            &fixture,
            &mut held,
            &[(FIRST, "eu", &[CREATE]), (SECOND, "eu", &[LOOKUP])],
        )
        .await;
        held.grant_more(&reg(FIRST), 1)
            .expect("the Session holds it");
        held.grant_more(&reg(SECOND), 1)
            .expect("the Session holds it");

        enqueue(&fixture, LOOKUP, eu()).await;
        let first = woken(&mut held);
        enqueue(&fixture, CREATE, eu()).await;
        let second = woken(&mut held);

        assert_eq!(first, Some(reg(SECOND)));
        assert_eq!(second, Some(reg(FIRST)));
    }

    #[tokio::test(start_paused = true)]
    async fn a_call_queued_for_another_group_wakes_only_the_registration_of_that_group() {
        let fixture = notifying_fixture().await;
        let mut held = SessionRegistrations::default();
        register_all(
            &fixture,
            &mut held,
            &[(FIRST, "eu", &[CREATE]), (SECOND, "us", &[CREATE])],
        )
        .await;
        held.grant_more(&reg(FIRST), 1)
            .expect("the Session holds it");
        held.grant_more(&reg(SECOND), 1)
            .expect("the Session holds it");

        enqueue(&fixture, CREATE, us()).await;
        let first = woken(&mut held);
        enqueue(&fixture, CREATE, eu()).await;
        let second = woken(&mut held);

        assert_eq!(first, Some(reg(SECOND)));
        assert_eq!(second, Some(reg(FIRST)));
    }

    #[tokio::test(start_paused = true)]
    async fn a_registration_subscribes_to_both_queues_of_each_op_once_the_backend_holds_it() {
        let fixture = notifying_fixture().await;
        let mut held = SessionRegistrations::default();

        register_all(&fixture, &mut held, &[(FIRST, "eu", &[CREATE, LOOKUP])]).await;

        let calls: Vec<FakeCall> = fixture
            .backend
            .take_calls()
            .into_iter()
            .filter(|call| matches!(call, FakeCall::Subscribe(_) | FakeCall::Register(_)))
            .collect();
        assert_eq!(calls.len(), 2);
        assert!(matches!(calls.first(), Some(FakeCall::Register(_))));
        assert_eq!(
            calls.get(1),
            Some(&FakeCall::Subscribe(vec![
                queue_of(CREATE, &eu()),
                queue_of(CREATE, &QueueGroup::Unassigned),
                queue_of(LOOKUP, &eu()),
                queue_of(LOOKUP, &QueueGroup::Unassigned),
            ]))
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_woken_registration_with_credits_makes_one_claim() {
        let fixture = notifying_fixture().await;
        let mut held = SessionRegistrations::default();
        register_all(&fixture, &mut held, &[(FIRST, "eu", &[CREATE])]).await;
        held.grant_more(&reg(FIRST), 2)
            .expect("the Session holds it");
        fixture.backend.take_calls();

        enqueue(&fixture, CREATE, eu()).await;
        let woken_reg = woken(&mut held).expect("the enqueue wakes the registration");
        with_sessions!(&fixture, |sessions| {
            sessions
                .claim(&fixture.instance, &mut held, &woken_reg)
                .await
                .expect("the claim is answered");
        });

        let claims: Vec<_> = fixture
            .backend
            .take_calls()
            .into_iter()
            .filter_map(|call| {
                let FakeCall::ClaimInvocations(request) = call else {
                    return None;
                };
                Some((request.reg_id, request.max))
            })
            .collect();
        assert_eq!(claims, vec![(reg(FIRST), 2)]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_registration_without_credits_is_not_woken_and_makes_no_claim_at_its_tick() {
        let fixture = notifying_fixture().await;
        let mut held = SessionRegistrations::default();
        register_all(&fixture, &mut held, &[(FIRST, "eu", &[CREATE])]).await;
        fixture.backend.take_calls();

        enqueue(&fixture, CREATE, eu()).await;
        let woken_reg = woken(&mut held);
        claim_once(&fixture, &mut held, FIRST).await;

        let claims = fixture
            .backend
            .take_calls()
            .into_iter()
            .filter(|call| matches!(call, FakeCall::ClaimInvocations(_)))
            .count();
        assert_eq!((woken_reg, claims), (None, 0));
    }

    #[tokio::test(start_paused = true)]
    async fn a_registration_is_answered_without_asking_the_backend_for_a_subscription() {
        use futures_util::FutureExt as _;

        let fixture = notifying_fixture().await;
        let _held_subscription = fixture.backend.hold_next_subscribe();
        let mut held = SessionRegistrations::default();

        let answered = with_sessions!(&fixture, |sessions| {
            sessions
                .register(&fixture.instance, &mut held, named(FIRST, "eu", &[CREATE]))
                .now_or_never()
        });

        assert!(matches!(answered, Some(Ok(_))), "{answered:?}");
        assert_eq!(subscribes(&fixture), 0);
        assert_eq!(held.reopen_requests().len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_resume_of_several_registrations_waits_for_no_subscription() {
        use futures_util::FutureExt as _;

        let fixture = notifying_fixture().await;
        let _held_subscription = fixture.backend.hold_next_subscribe();
        let mut held = SessionRegistrations::default();
        let request = ResumeRequest {
            registrations: [FIRST, SECOND, THIRD]
                .map(|reg_id| named(reg_id, "eu", &[CREATE]))
                .to_vec(),
            in_flight: Vec::new(),
        };

        let answered = with_sessions!(&fixture, |sessions| {
            sessions
                .resume(&fixture.instance, &mut held, request)
                .now_or_never()
        });

        assert!(matches!(answered, Some(Ok(_))), "{answered:?}");
        assert_eq!(subscribes(&fixture), 0);
        assert_eq!(held.reopen_requests().len(), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn a_registration_is_accepted_while_the_backend_holds_its_subscription_and_waits_for_its_poll()
     {
        let local = local_clock();
        let fixture = fixture_reading(backend_clock(), Arc::<ManualClock>::clone(&local)).await;
        fixture.backend.notifying();
        let _bounded = Watchdog::watch("a registration that waits for its subscription");
        let gate = fixture.backend.hold_next_subscribe();
        let mut held = SessionRegistrations::default();

        let ((), entered) = tokio::join!(
            register_all(&fixture, &mut held, &[(FIRST, "eu", &[CREATE])]),
            async {
                let entered = tokio::time::timeout(REGISTER_BOUND, gate.entered()).await;
                local
                    .advance(QueueWatch::OPEN_BOUND)
                    .expect("test time stays in range");
                entered
            }
        );

        assert!(entered.is_ok(), "the registration tried to subscribe");
        assert!(held.holds(&reg(FIRST)));
        assert!(fixture.backend.registration(&reg(FIRST)).is_some());
        assert_eq!(fixture.backend.open_subscriptions(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn a_registration_is_accepted_when_the_backend_refuses_its_subscription() {
        let fixture = notifying_fixture().await;
        fixture.backend.fail(FailingMethod::Subscribe, 1);
        let mut held = SessionRegistrations::default();

        register_all(&fixture, &mut held, &[(FIRST, "eu", &[CREATE])]).await;

        assert!(held.holds(&reg(FIRST)));
        assert!(fixture.backend.registration(&reg(FIRST)).is_some());
        assert_eq!(fixture.backend.open_subscriptions(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn a_backend_that_publishes_nothing_is_not_subscribed_to() {
        let fixture = fixture().await;
        let mut held = SessionRegistrations::default();

        register_all(&fixture, &mut held, &[(FIRST, "eu", &[CREATE])]).await;

        let subscribes = fixture
            .backend
            .take_calls()
            .into_iter()
            .filter(|call| matches!(call, FakeCall::Subscribe(_)))
            .count();
        assert_eq!(subscribes, 0);
    }

    #[tokio::test(start_paused = true)]
    async fn a_registration_that_is_given_up_lets_go_of_its_subscription() {
        let fixture = notifying_fixture().await;
        let mut held = SessionRegistrations::default();
        register_all(&fixture, &mut held, &[(FIRST, "eu", &[CREATE])]).await;
        assert_eq!(fixture.backend.open_subscriptions(), 1);

        with_sessions!(&fixture, |sessions| {
            sessions
                .deregister(&mut held, &reg(FIRST))
                .await
                .expect("the Session holds the registration");
        });

        assert_eq!(fixture.backend.open_subscriptions(), 0);
    }

    /// What the Session's loop does when a claim tick finds a closed watch: asks for the subscriptions of the
    /// registrations that need one, has the Backend answer each, and hands the answers back. Returns the
    /// registrations that were still held when their answer arrived.
    async fn reopen_once(fixture: &Fixture, held: &mut SessionRegistrations) -> Vec<RegId> {
        let mut answered = Vec::new();
        for (ticket, channels) in held.reopen_requests() {
            let reg_id = ticket.reg_id();
            let outcome = with_sessions!(fixture, |sessions| {
                sessions.reopen_queue_watch(ticket, &channels).await
            });
            if held.watch_reopened(&reg_id, outcome) {
                answered.push(reg_id);
            }
        }
        answered
    }

    #[tokio::test(start_paused = true)]
    async fn a_claim_subscribes_nothing_for_a_registration_whose_watch_is_closed() {
        let fixture = notifying_fixture().await;
        fixture.backend.fail(FailingMethod::Subscribe, 1);
        let mut held = SessionRegistrations::default();
        register_all(&fixture, &mut held, &[(FIRST, "eu", &[CREATE])]).await;
        assert_eq!(subscribes(&fixture), 1, "the registration's own attempt");

        claim_once(&fixture, &mut held, FIRST).await;

        assert_eq!(subscribes(&fixture), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn a_registration_whose_subscription_was_refused_is_subscribed_again_by_the_next_reopen()
    {
        let fixture = notifying_fixture().await;
        fixture.backend.fail(FailingMethod::Subscribe, 1);
        let mut held = SessionRegistrations::default();
        register_all(&fixture, &mut held, &[(FIRST, "eu", &[CREATE])]).await;
        held.grant_more(&reg(FIRST), 1)
            .expect("the Session holds it");
        enqueue(&fixture, CREATE, eu()).await;
        let before = woken(&mut held);

        let reopened = reopen_once(&fixture, &mut held).await;
        enqueue(&fixture, CREATE, eu()).await;
        let after = woken(&mut held);

        assert_eq!(
            (
                before,
                reopened,
                after,
                fixture.backend.open_subscriptions()
            ),
            (None, vec![reg(FIRST)], Some(reg(FIRST)), 1)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_registration_whose_subscription_timed_out_is_subscribed_again_by_the_next_reopen() {
        let local = local_clock();
        let fixture = fixture_reading(backend_clock(), Arc::<ManualClock>::clone(&local)).await;
        fixture.backend.notifying();
        let gate = fixture.backend.hold_next_subscribe();
        let mut held = SessionRegistrations::default();
        tokio::join!(
            register_all(&fixture, &mut held, &[(FIRST, "eu", &[CREATE])]),
            async {
                tokio::time::timeout(REGISTER_BOUND, gate.entered())
                    .await
                    .expect("the registration tried to subscribe");
                local
                    .advance(QueueWatch::OPEN_BOUND)
                    .expect("test time stays in range");
            }
        );
        held.grant_more(&reg(FIRST), 1)
            .expect("the Session holds it");
        drop(gate);

        let reopened = reopen_once(&fixture, &mut held).await;
        enqueue(&fixture, CREATE, eu()).await;

        assert_eq!(
            (reopened, woken(&mut held)),
            (vec![reg(FIRST)], Some(reg(FIRST)))
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_registration_with_an_open_subscription_is_not_reopened() {
        let fixture = notifying_fixture().await;
        let mut held = SessionRegistrations::default();
        register_all(&fixture, &mut held, &[(FIRST, "eu", &[CREATE])]).await;

        let first = reopen_once(&fixture, &mut held).await;
        let second = reopen_once(&fixture, &mut held).await;

        assert_eq!(
            (first, second, subscribes(&fixture)),
            (Vec::new(), Vec::new(), 1)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_subscription_refused_again_by_a_reopen_is_asked_for_again_by_the_next_one() {
        let fixture = notifying_fixture().await;
        fixture.backend.fail(FailingMethod::Subscribe, 2);
        let mut held = SessionRegistrations::default();
        register_all(&fixture, &mut held, &[(FIRST, "eu", &[CREATE])]).await;
        fixture.backend.take_calls();

        reopen_once(&fixture, &mut held).await;
        let after_the_refused_reopen = fixture.backend.open_subscriptions();
        reopen_once(&fixture, &mut held).await;

        assert_eq!(
            (
                after_the_refused_reopen,
                subscribes(&fixture),
                fixture.backend.open_subscriptions()
            ),
            (0, 2, 1)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn the_answer_of_a_refused_reopen_leaves_the_watch_closed() {
        let fixture = notifying_fixture().await;
        fixture.backend.fail(FailingMethod::Subscribe, 2);
        let mut held = SessionRegistrations::default();
        register_all(&fixture, &mut held, &[(FIRST, "eu", &[CREATE])]).await;

        let refused = reopen_once(&fixture, &mut held).await;
        let accepted = reopen_once(&fixture, &mut held).await;

        assert_eq!((refused, accepted), (Vec::new(), vec![reg(FIRST)]));
    }

    #[tokio::test(start_paused = true)]
    async fn a_reopen_asked_for_and_not_answered_is_not_asked_for_again() {
        let fixture = notifying_fixture().await;
        fixture.backend.fail(FailingMethod::Subscribe, 1);
        let mut held = SessionRegistrations::default();
        register_all(&fixture, &mut held, &[(FIRST, "eu", &[CREATE])]).await;

        let asked = held.reopen_requests();
        let asked_again = held.reopen_requests();

        assert_eq!(
            (
                asked
                    .iter()
                    .map(|(ticket, _)| ticket.reg_id())
                    .collect::<Vec<_>>(),
                asked_again.len()
            ),
            (vec![reg(FIRST)], 0)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn the_answer_to_a_reopen_of_a_registration_given_up_meanwhile_is_dropped() {
        let fixture = notifying_fixture().await;
        fixture.backend.fail(FailingMethod::Subscribe, 1);
        let mut held = SessionRegistrations::default();
        register_all(&fixture, &mut held, &[(FIRST, "eu", &[CREATE])]).await;
        let asked = held.reopen_requests();
        let (ticket, channels) = asked.first().expect("the closed watch asked");
        let outcome = with_sessions!(&fixture, |sessions| {
            sessions.reopen_queue_watch(*ticket, channels).await
        });
        with_sessions!(&fixture, |sessions| {
            sessions
                .deregister(&mut held, &reg(FIRST))
                .await
                .expect("the Session holds the registration");
        });

        let kept = held.watch_reopened(&reg(FIRST), outcome);

        assert!(!kept);
        assert_eq!(fixture.backend.open_subscriptions(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn a_registration_reports_its_queue_watch_open_once_the_subscription_came() {
        let fixture = notifying_fixture().await;
        fixture.backend.fail(FailingMethod::Subscribe, 1);
        let mut held = SessionRegistrations::default();
        register_all(&fixture, &mut held, &[(FIRST, "eu", &[CREATE])]).await;

        let before = held.queue_watch_is_open(&reg(FIRST));
        reopen_once(&fixture, &mut held).await;

        assert_eq!(
            (
                before,
                held.queue_watch_is_open(&reg(FIRST)),
                held.queue_watch_is_open(&reg(SECOND))
            ),
            (false, true, false),
            "closed before the subscription, open after it, and no registration that is not held is open"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_registration_whose_backend_publishes_nothing_never_reports_its_queue_watch_open() {
        let fixture = fixture().await;
        let mut held = SessionRegistrations::default();
        register_all(&fixture, &mut held, &[(FIRST, "eu", &[CREATE])]).await;

        reopen_once(&fixture, &mut held).await;

        assert!(!held.queue_watch_is_open(&reg(FIRST)));
    }

    #[tokio::test(start_paused = true)]
    async fn a_backend_that_publishes_nothing_is_not_asked_to_reopen() {
        let fixture = fixture().await;
        let mut held = SessionRegistrations::default();
        register_all(&fixture, &mut held, &[(FIRST, "eu", &[CREATE])]).await;

        let reopened = reopen_once(&fixture, &mut held).await;

        assert_eq!((reopened, subscribes(&fixture)), (Vec::new(), 0));
    }

    #[tokio::test(start_paused = true)]
    async fn a_registration_that_polls_says_so_once_in_a_warning_and_says_when_it_is_woken_again() {
        let fixture = notifying_fixture().await;
        fixture.backend.fail(FailingMethod::Subscribe, 3);
        let log = LogBuffer::default();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(log.clone())
            .with_ansi(false)
            .finish();
        let _installed = crate::test_support::set_logger(subscriber);
        let mut held = SessionRegistrations::default();

        register_all(&fixture, &mut held, &[(FIRST, "eu", &[CREATE])]).await;
        reopen_once(&fixture, &mut held).await;
        reopen_once(&fixture, &mut held).await;
        let while_closed = log.text();
        reopen_once(&fixture, &mut held).await;
        let once_open = log.text();

        assert_eq!(
            (
                while_closed.matches("WARN").count(),
                while_closed.contains("queue watch is open again"),
                once_open.matches("WARN").count(),
                once_open.matches("INFO").count(),
                once_open.contains("queue watch is open again"),
            ),
            (1, false, 1, 1, true),
            "{once_open}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn the_lines_a_queue_watch_logs_name_the_registration_they_are_about() {
        let fixture = notifying_fixture().await;
        fixture.backend.fail(FailingMethod::Subscribe, 2);
        let log = LogBuffer::default();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(log.clone())
            .with_ansi(false)
            .finish();
        let _installed = crate::test_support::set_logger(subscriber);
        let mut held = SessionRegistrations::default();

        register_all(
            &fixture,
            &mut held,
            &[(FIRST, "eu", &[CREATE]), (SECOND, "eu", &[CREATE])],
        )
        .await;
        reopen_once(&fixture, &mut held).await;

        let text = log.text();
        let lines_of = |level: &str, reg_id: &str| {
            text.lines()
                .filter(|line| {
                    line.contains(level)
                        && line.contains("queue watch")
                        && line.contains(&format!("reg_id={reg_id}"))
                })
                .count()
        };
        assert_eq!(
            (
                lines_of("WARN", FIRST),
                lines_of("WARN", SECOND),
                lines_of("INFO", FIRST),
                lines_of("INFO", SECOND),
            ),
            (1, 1, 1, 1),
            "{text}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_subscription_that_ended_is_said_once_and_its_registration_is_woken_again_by_the_next_reopen()
     {
        let fixture = notifying_fixture().await;
        fixture.backend.fail(FailingMethod::Subscribe, 1);
        let log = LogBuffer::default();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(log.clone())
            .with_ansi(false)
            .finish();
        let _installed = crate::test_support::set_logger(subscriber);
        let mut held = SessionRegistrations::default();
        register_all(&fixture, &mut held, &[(FIRST, "eu", &[CREATE])]).await;
        held.grant_more(&reg(FIRST), 1)
            .expect("the Session holds it");
        reopen_once(&fixture, &mut held).await;

        fixture.backend.fail(FailingMethod::Subscribe, 1);
        fixture.backend.end_subscriptions();
        serve_until_quiet(&fixture).await;
        let while_ended = woken(&mut held);
        let warnings_once_ended = log.text().matches("WARN").count();
        fixture.backend.fail(FailingMethod::Subscribe, 1);
        reopen_once(&fixture, &mut held).await;
        let after_the_failed_reopen = log.text();
        reopen_once(&fixture, &mut held).await;
        enqueue(&fixture, CREATE, eu()).await;

        assert_eq!(
            (
                while_ended,
                warnings_once_ended,
                after_the_failed_reopen.matches("WARN").count(),
                after_the_failed_reopen.matches("INFO").count(),
                log.text().matches("INFO").count(),
                woken(&mut held),
            ),
            (None, 2, 2, 1, 2, Some(reg(FIRST))),
            "{}",
            log.text()
        );
    }

    const FOURTH: &str = "r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e04";

    /// What the claims the node's wakes led to did: each registration that claimed, with how many invocations
    /// it took, or `None` where the Backend failed the claim. It claims for each wake until none is left.
    async fn claims_the_wakes_lead_to(
        fixture: &Fixture,
        held: &mut SessionRegistrations,
    ) -> Vec<(RegId, Option<usize>)> {
        let mut claimed = Vec::new();
        while let Some(reg_id) = woken(held) {
            let answer = with_sessions!(fixture, |sessions| {
                sessions.claim(&fixture.instance, held, &reg_id).await
            });
            claimed.push((reg_id, answer.ok().map(|taken| taken.len())));
        }
        claimed
    }

    async fn granted_registrations(
        fixture: &Fixture,
        held: &mut SessionRegistrations,
        ids: &[&str],
    ) {
        let requests: Vec<(&str, &str, &[&str])> =
            ids.iter().map(|id| (*id, "eu", &[CREATE][..])).collect();
        register_all(fixture, held, &requests).await;
        for id in ids {
            held.grant_more(&reg(id), 1).expect("the Session holds it");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_call_queued_wakes_one_registration_of_a_thousand_and_the_next_finds_nothing() {
        let fixture = notifying_fixture().await;
        let ids: Vec<String> = (1..=1000)
            .map(|n| format!("r_0192f8a4-7b3c-7d2e-9f10-{n:012x}"))
            .collect();
        let mut sessions: Vec<SessionRegistrations> = Vec::new();
        for chunk in ids.chunks(4) {
            let mut held = SessionRegistrations::default();
            let chunk: Vec<&str> = chunk.iter().map(String::as_str).collect();
            granted_registrations(&fixture, &mut held, &chunk).await;
            sessions.push(held);
        }
        fixture.backend.take_calls();

        queued_call(&fixture).await;
        enqueue(&fixture, CREATE, eu()).await;
        let mut claimed = Vec::new();
        loop {
            let woke = sessions
                .iter_mut()
                .enumerate()
                .find_map(|(index, held)| Some((index, woken(held)?)));
            let Some((index, reg_id)) = woke else {
                break;
            };
            let held = &mut sessions[index];
            let taken = with_sessions!(&fixture, |node| {
                node.claim(&fixture.instance, held, &reg_id).await
            })
            .expect("the claim is answered");
            claimed.push((reg_id, taken.len()));
        }

        assert_eq!(
            (claimed, claim_requests(&fixture).len()),
            (vec![(reg(&ids[0]), 1), (reg(&ids[1]), 0)], 2)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_retry_that_avoids_the_session_of_the_registration_the_wake_reached_is_taken_by_the_other_session()
     {
        let fixture = notifying_fixture().await;
        let mut avoiding = SessionRegistrations::default();
        let mut other = SessionRegistrations::default();
        granted_registrations(&fixture, &mut avoiding, &[FIRST]).await;
        let other_instance = instance("session-2", "orders-app");
        with_sessions!(&fixture, |sessions| {
            sessions
                .register(&other_instance, &mut other, named(SECOND, "eu", &[CREATE]))
                .await
                .expect("the registration is accepted");
        });
        reopen_once(&fixture, &mut other).await;
        other
            .grant_more(&reg(SECOND), 1)
            .expect("the Session holds it");
        let call_id = queued_call_avoiding(
            &fixture,
            |_policy| {},
            Ts::try_from(LOCAL_START_MICROS + 3_600_000_000).expect("the test expiry is valid"),
            Some(fixture.instance.session_id.clone()),
        )
        .await;
        enqueue(&fixture, CREATE, eu()).await;

        let first = woken(&mut avoiding);
        let passed_over = with_sessions!(&fixture, |sessions| {
            sessions
                .claim(&fixture.instance, &mut avoiding, &reg(FIRST))
                .await
                .expect("the claim is answered")
        });
        let second = woken(&mut other);
        let taken = with_sessions!(&fixture, |sessions| {
            sessions
                .claim(&other_instance, &mut other, &reg(SECOND))
                .await
                .expect("the claim is answered")
        });

        assert_eq!(
            (
                first,
                passed_over.len(),
                second,
                taken
                    .iter()
                    .map(|invocation| invocation.attempt_ref.call_id)
                    .collect::<Vec<_>>(),
            ),
            (Some(reg(FIRST)), 0, Some(reg(SECOND)), vec![call_id])
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_call_queued_for_a_targeted_group_wakes_a_registration_of_that_group_which_takes_it()
    {
        let fixture = notifying_fixture().await;
        let mut held = SessionRegistrations::default();
        register_all(
            &fixture,
            &mut held,
            &[(FIRST, "us", &[CREATE]), (SECOND, "eu", &[CREATE])],
        )
        .await;
        for id in [FIRST, SECOND] {
            held.grant_more(&reg(id), 1).expect("the Session holds it");
        }
        let call_id = queued_call(&fixture).await;
        enqueue(&fixture, CREATE, eu()).await;

        let woke = woken(&mut held);
        let taken = with_sessions!(&fixture, |sessions| {
            sessions
                .claim(&fixture.instance, &mut held, &reg(SECOND))
                .await
                .expect("the claim is answered")
        });
        let then = woken(&mut held);

        assert_eq!(
            (
                woke,
                taken
                    .iter()
                    .map(|invocation| invocation.attempt_ref.call_id)
                    .collect::<Vec<_>>(),
                then
            ),
            (Some(reg(SECOND)), vec![call_id], None)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_woken_registration_whose_credit_went_to_a_claim_meanwhile_passes_the_wake_on() {
        let fixture = notifying_fixture().await;
        let mut held = SessionRegistrations::default();
        granted_registrations(&fixture, &mut held, &[FIRST, SECOND]).await;
        enqueue(&fixture, CREATE, eu()).await;
        let first = woken(&mut held);
        let spent = AttemptRef {
            call_id: CallId::generate(),
            branch: Branch::Unicast,
            attempt: AttemptNumber::FIRST,
        };

        held.claimed(&reg(FIRST), [spent])
            .expect("the Session holds it");

        assert_eq!(
            (first, woken(&mut held)),
            (Some(reg(FIRST)), Some(reg(SECOND)))
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_woken_registration_whose_responder_drains_before_it_claims_passes_the_wake_on() {
        let fixture = notifying_fixture().await;
        let mut draining = SessionRegistrations::default();
        let mut staying = SessionRegistrations::default();
        granted_registrations(&fixture, &mut draining, &[FIRST]).await;
        granted_registrations(&fixture, &mut staying, &[SECOND]).await;
        enqueue(&fixture, CREATE, eu()).await;
        let first = woken(&mut draining);

        draining.stop_credits();

        assert_eq!(
            (first, woken(&mut staying)),
            (Some(reg(FIRST)), Some(reg(SECOND)))
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_responder_that_drains_is_woken_by_no_queue() {
        let fixture = notifying_fixture().await;
        let mut draining = SessionRegistrations::default();
        granted_registrations(&fixture, &mut draining, &[FIRST]).await;
        draining.stop_credits();

        enqueue(&fixture, CREATE, eu()).await;

        assert_eq!(woken(&mut draining), None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_woken_registration_whose_session_ends_before_it_claims_passes_the_wake_to_another_session()
     {
        let fixture = notifying_fixture().await;
        let mut ending = SessionRegistrations::default();
        let mut staying = SessionRegistrations::default();
        granted_registrations(&fixture, &mut ending, &[FIRST]).await;
        granted_registrations(&fixture, &mut staying, &[SECOND]).await;
        enqueue(&fixture, CREATE, eu()).await;
        let first = woken(&mut ending);

        drop(ending);

        assert_eq!(
            (first, woken(&mut staying)),
            (Some(reg(FIRST)), Some(reg(SECOND)))
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_claim_the_backend_did_not_apply_passes_the_wake_to_the_next_registration() {
        let fixture = notifying_fixture().await;
        let mut held = SessionRegistrations::default();
        granted_registrations(&fixture, &mut held, &[FIRST, SECOND]).await;
        queued_call(&fixture).await;
        enqueue(&fixture, CREATE, eu()).await;
        fixture.backend.fail(FailingMethod::ClaimInvocations, 1);

        let claimed = claims_the_wakes_lead_to(&fixture, &mut held).await;

        assert_eq!(
            claimed,
            vec![
                (reg(FIRST), None),
                (reg(SECOND), Some(1)),
                (reg(FIRST), Some(0)),
            ]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_claim_whose_answer_was_lost_passes_the_wake_on_and_is_owed_a_repeat() {
        let fixture = notifying_fixture().await;
        let mut held = SessionRegistrations::default();
        granted_registrations(&fixture, &mut held, &[FIRST, SECOND]).await;
        queued_call(&fixture).await;
        enqueue(&fixture, CREATE, eu()).await;
        fixture.backend.fail(FailingMethod::ClaimAnswerLost, 1);

        let first = claims_the_wakes_lead_to(&fixture, &mut held).await;

        assert_eq!(
            (
                first.first().copied(),
                first.get(1).copied(),
                held.unanswered_claims()
            ),
            (
                Some((reg(FIRST), None)),
                Some((reg(SECOND), Some(0))),
                vec![reg(FIRST)]
            )
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_repeat_of_a_claim_whose_answer_was_lost_replays_and_passes_the_wake_on() {
        let fixture = notifying_fixture().await;
        let mut held = SessionRegistrations::default();
        granted_registrations(&fixture, &mut held, &[FIRST, SECOND]).await;
        fixture.backend.fail(FailingMethod::ClaimAnswerLost, 1);
        let lost = with_sessions!(&fixture, |sessions| {
            sessions
                .claim(&fixture.instance, &mut held, &reg(FIRST))
                .await
        });
        queued_call(&fixture).await;
        enqueue(&fixture, CREATE, eu()).await;
        let first = woken(&mut held);

        let replayed = with_sessions!(&fixture, |sessions| {
            sessions
                .claim(&fixture.instance, &mut held, &reg(FIRST))
                .await
                .expect("the repeat is replayed")
        });

        assert_eq!(
            (
                lost.is_err(),
                first,
                replayed.len(),
                woken(&mut held),
                held.unanswered_claims()
            ),
            (true, Some(reg(FIRST)), 0, Some(reg(SECOND)), vec![])
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_claim_that_stops_at_the_bound_of_a_turn_goes_on_next_turn_and_wakes_the_next_registration()
     {
        let (fixture, mut held, first) = registered_behind(4 * 256 + 1, 2).await;
        held.release(&first).expect("the Session holds it");
        let mut held = SessionRegistrations::default();
        granted_registrations(&fixture, &mut held, &[FIRST, SECOND]).await;
        fixture.backend.take_calls();
        enqueue(&fixture, CREATE, eu()).await;
        let woken_first = woken(&mut held);

        let taken = with_sessions!(&fixture, |sessions| {
            sessions
                .claim(&fixture.instance, &mut held, &reg(FIRST))
                .await
                .expect("the turn is answered")
        });

        assert_eq!(
            (
                woken_first,
                taken.len(),
                held.continuing_claims(),
                woken(&mut held)
            ),
            (Some(reg(FIRST)), 0, vec![reg(FIRST)], Some(reg(SECOND)))
        );
    }

    #[tokio::test(start_paused = true)]
    async fn the_registrations_of_two_groups_of_one_op_are_each_woken_by_their_own_queue() {
        let fixture = notifying_fixture().await;
        let mut held = SessionRegistrations::default();
        register_all(
            &fixture,
            &mut held,
            &[
                (FIRST, "eu", &[CREATE]),
                (SECOND, "eu", &[CREATE]),
                (THIRD, "us", &[CREATE]),
                (FOURTH, "us", &[CREATE]),
            ],
        )
        .await;
        for id in [FIRST, SECOND, THIRD, FOURTH] {
            held.grant_more(&reg(id), 1).expect("the Session holds it");
        }

        enqueue(&fixture, CREATE, us()).await;
        let of_us = woken(&mut held);
        let none_else = woken(&mut held);
        claim_once(&fixture, &mut held, THIRD).await;
        enqueue(&fixture, CREATE, QueueGroup::Unassigned).await;
        let mut unassigned = Vec::new();
        while let Some(reg_id) = woken(&mut held) {
            unassigned.push(reg_id);
        }
        unassigned.sort();

        assert_eq!(
            (of_us, none_else, unassigned),
            (Some(reg(THIRD)), None, vec![reg(FIRST), reg(FOURTH)])
        );
    }
}

#[tokio::test]
async fn a_claim_the_node_repeats_after_a_failure_keeps_its_claim_id() {
    let fixture = fixture().await;
    let mut held = SessionRegistrations::default();
    let registered = with_sessions!(&fixture, |sessions| {
        sessions
            .register(&fixture.instance, &mut held, request(&[CREATE]))
            .await
            .expect("the registration is accepted")
    });
    held.grant_more(&registered.reg_id, 1)
        .expect("the Session holds it");
    queued_call(&fixture).await;
    fixture.backend.fail(FailingMethod::ClaimInvocations, 1);
    fixture.backend.take_calls();
    let cel = cel_compiler();
    let defaults = authz_defaults();
    let sessions = sessions(&fixture, &cel, &defaults);

    sessions
        .claim(&fixture.instance, &mut held, &registered.reg_id)
        .await
        .expect_err("the claim was never sent");
    sessions
        .claim(&fixture.instance, &mut held, &registered.reg_id)
        .await
        .expect("the repeated claim is answered");

    let claims: Vec<_> = fixture
        .backend
        .take_calls()
        .into_iter()
        .filter_map(|call| {
            if let FakeCall::ClaimInvocations(request) = call {
                Some(request.claim_id)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(claims.len(), 2);
    assert_eq!(claims[0], claims[1]);
}

/// How many claims one call of `claim` makes, and how many invocations it returns, when `junk` queued
/// invocations of the registration's queue, whose queue expiry has come, are ahead of the one it may take.
async fn claims_made_behind(junk: usize) -> (usize, usize) {
    let clock = backend_clock();
    let fixture = fixture_on(Arc::clone(&clock)).await;
    fixture.backend.notifying();
    let mut held = SessionRegistrations::default();
    let registered = with_sessions!(&fixture, |sessions| {
        sessions
            .register(&fixture.instance, &mut held, request(&[CREATE]))
            .await
            .expect("the registration is accepted")
    });
    held.grant_more(&registered.reg_id, 2)
        .expect("the Session holds it");
    let soon = Ts::try_from(clock.now().unix_micros() + 1_000_000).expect("the expiry is valid");
    for _ in 0..junk {
        queued_call_expiring_at(&fixture, |_policy| {}, soon).await;
    }
    queued_call(&fixture).await;
    clock
        .advance(Duration::from_secs(2))
        .expect("test time stays in range");
    fixture.backend.take_calls();

    let claimed = with_sessions!(&fixture, |sessions| {
        sessions
            .claim_through(&fixture.instance, &mut held, &registered.reg_id)
            .await
            .expect("the claim is answered")
    });

    let claims = fixture
        .backend
        .take_calls()
        .into_iter()
        .filter(|call| matches!(call, FakeCall::ClaimInvocations(_)))
        .count();
    (claims, claimed.len())
}

/// A registration with `credits`, and ahead of the one invocation it may take `junk` queued invocations whose queue
/// expiry has come.
async fn registered_behind(junk: usize, credits: u32) -> (Fixture, SessionRegistrations, RegId) {
    let clock = backend_clock();
    let fixture = fixture_on(Arc::clone(&clock)).await;
    fixture.backend.notifying();
    let mut held = SessionRegistrations::default();
    let registered = with_sessions!(&fixture, |sessions| {
        sessions
            .register(&fixture.instance, &mut held, request(&[CREATE]))
            .await
            .expect("the registration is accepted")
    });
    held.grant_more(&registered.reg_id, credits)
        .expect("the Session holds it");
    let soon = Ts::try_from(clock.now().unix_micros() + 1_000_000).expect("the expiry is valid");
    for _ in 0..junk {
        queued_call_expiring_at(&fixture, |_policy| {}, soon).await;
    }
    queued_call(&fixture).await;
    clock
        .advance(Duration::from_secs(2))
        .expect("test time stays in range");
    fixture.backend.take_calls();
    (fixture, held, registered.reg_id)
}

fn claim_requests(fixture: &Fixture) -> Vec<ClaimRequest> {
    fixture
        .backend
        .take_calls()
        .into_iter()
        .filter_map(|call| {
            if let FakeCall::ClaimInvocations(request) = call {
                Some(request)
            } else {
                None
            }
        })
        .collect()
}

/// The claims the Session makes one after the other for a registration while its last claim has a continuation to
/// go on from, each with what it answered and came to.
async fn claims_while_continuing(
    sessions: &ResponderSessions<'_>,
    fixture: &Fixture,
    held: &mut SessionRegistrations,
    reg_id: &RegId,
) -> Vec<(Result<Vec<Invocation>, RegistrationError>, ClaimOutcome)> {
    let mut claims = Vec::new();
    loop {
        let Some(begun) = sessions
            .begin_claim(&fixture.instance, held, reg_id)
            .expect("the Session holds the registration")
        else {
            return claims;
        };
        let answered = sessions.ask_claim(&begun).await;
        claims.push(ResponderSessions::finish_claim_with_outcome(
            held, &begun, answered,
        ));
        if !held.is_continuing(reg_id) {
            return claims;
        }
    }
}

async fn one_turn(
    fixture: &Fixture,
    held: &mut SessionRegistrations,
    reg_id: &RegId,
) -> Vec<Invocation> {
    with_sessions!(fixture, |sessions| {
        sessions
            .claim(&fixture.instance, held, reg_id)
            .await
            .expect("the claim is answered")
    })
}

#[tokio::test]
async fn a_claim_that_stopped_at_the_bound_is_followed_by_one_that_goes_on_from_its_continuation_whatever_the_session_handled_between()
 {
    let (fixture, mut held, reg_id) = registered_behind(4 * 256 + 1, 2).await;

    let first = one_turn(&fixture, &mut held, &reg_id).await;
    let first_requests = claim_requests(&fixture);
    assert_eq!(
        (first.len(), first_requests.len()),
        (0, 1),
        "one claim passes over 256 entries and stops at the bound"
    );
    assert_eq!(first_requests[0].continuation, None);
    assert_eq!(
        held.continuing_claims(),
        vec![reg_id],
        "the registration's next claim goes on from where it stopped, with no wake or tick"
    );

    with_sessions!(&fixture, |sessions| {
        sessions
            .renew(&fixture.instance, &mut held)
            .await
            .expect("the frame between the claims is handled")
    });
    assert!(
        fixture
            .backend
            .take_calls()
            .iter()
            .any(|call| matches!(call, FakeCall::Renew { .. })),
        "the Session handled a frame between two claims"
    );
    let mut continuations = Vec::new();
    let mut taken = 0;
    while held.is_continuing(&reg_id) {
        taken += one_turn(&fixture, &mut held, &reg_id).await.len();
        continuations.extend(
            claim_requests(&fixture)
                .into_iter()
                .map(|request| request.continuation),
        );
    }
    assert_eq!(
        (
            taken,
            continuations.len(),
            continuations.iter().all(Option::is_some)
        ),
        (1, 4, true),
        "four more claims go on from the entries the earlier ones passed over, never from the head, and the last takes the invocation"
    );
    assert_eq!(held.continuing_claims(), Vec::<RegId>::new());
}

#[tokio::test]
async fn a_chain_whose_early_claim_passed_over_an_invocation_says_so_though_its_last_claim_passed_over_none()
 {
    let clock = backend_clock();
    let fixture = fixture_on(Arc::clone(&clock)).await;
    fixture.backend.notifying();
    let mut held = SessionRegistrations::default();
    let registered = with_sessions!(&fixture, |sessions| {
        sessions
            .register(&fixture.instance, &mut held, request(&[CREATE]))
            .await
            .expect("the registration is accepted")
    });
    held.grant_more(&registered.reg_id, 2)
        .expect("the Session holds it");
    let far = Ts::try_from(clock.now().unix_micros() + 3_600_000_000).expect("the expiry is valid");
    queued_call_avoiding(
        &fixture,
        |_policy| {},
        far,
        Some(fixture.instance.session_id.clone()),
    )
    .await;
    let soon = Ts::try_from(clock.now().unix_micros() + 500_000).expect("the expiry is valid");
    for _ in 0..ostrel_backend::CLAIM_PASS_BOUND {
        queued_call_expiring_at(&fixture, |_policy| {}, soon).await;
    }
    clock
        .advance(Duration::from_millis(600))
        .expect("test time stays in range");
    fixture.backend.take_calls();

    let claims = with_sessions!(&fixture, |sessions| {
        claims_while_continuing(&sessions, &fixture, &mut held, &registered.reg_id).await
    });

    assert_eq!(
        (
            claims
                .iter()
                .map(|(answer, outcome)| (
                    answer.as_ref().expect("the claims are answered").len(),
                    outcome.clone()
                ))
                .collect::<Vec<_>>(),
            claim_requests(&fixture).len()
        ),
        (
            vec![
                (0, ClaimOutcome::UnfinishedPassedOver),
                (0, ClaimOutcome::TookNothing)
            ],
            2
        ),
        "the first claim stopped at the bound with entries left to read and passed over an invocation another registration may take, which its wake must reach; the second ran out of entries"
    );
}

#[tokio::test]
async fn a_drain_read_between_two_claims_that_go_on_from_a_continuation_stops_them() {
    let (fixture, mut held, reg_id) = registered_behind(4 * 256 + 1, 2).await;
    one_turn(&fixture, &mut held, &reg_id).await;
    assert_eq!(claim_requests(&fixture).len(), 1);

    held.stop_credits();
    let after = one_turn(&fixture, &mut held, &reg_id).await;

    assert_eq!(after.len(), 0);
    assert_eq!(
        claim_requests(&fixture).len(),
        0,
        "no claim is made after the Drain"
    );
    assert_eq!(held.continuing_claims(), Vec::<RegId>::new());
}

#[tokio::test]
async fn a_lost_claim_that_went_on_from_a_continuation_is_repeated_once_with_it_after_a_drain_and_nothing_is_owed_after()
 {
    let (fixture, mut held, reg_id) = registered_behind(600, 2).await;
    fixture
        .backend
        .fail_after(FailingMethod::ClaimAnswerLost, 1, 1);
    one_turn(&fixture, &mut held, &reg_id).await;
    with_sessions!(&fixture, |sessions| {
        sessions
            .claim(&fixture.instance, &mut held, &reg_id)
            .await
            .expect_err("the answer of the second claim was lost");
    });
    let made = claim_requests(&fixture);
    assert_eq!(made.len(), 2, "the second claim lost its answer");
    assert_eq!(held.unanswered_claims(), vec![reg_id]);

    held.stop_credits();
    one_turn(&fixture, &mut held, &reg_id).await;
    let repeated = claim_requests(&fixture);

    assert_eq!(
        repeated,
        vec![made[1].clone()],
        "exactly one request: the repeat, with its id and its continuation"
    );
    assert_eq!(held.unanswered_claims(), Vec::<RegId>::new());
}

#[tokio::test]
async fn a_claim_that_stopped_at_the_bound_is_made_again_at_once_until_the_invocation_is_reached() {
    let mut made = Vec::new();
    for junk in [0, 255, 256, 257, 600] {
        made.push((junk, claims_made_behind(junk).await));
    }

    assert_eq!(
        made,
        vec![
            (0, (1, 1)),
            (255, (1, 1)),
            (256, (1, 1)),
            (257, (2, 1)),
            (600, (3, 1)),
        ],
        "claim calls and invocations returned, by the entries passed over ahead of the one it may take"
    );
}

#[tokio::test]
async fn a_claim_that_fails_after_an_earlier_one_of_the_same_call_still_delivers_what_the_earlier_took()
 {
    let clock = backend_clock();
    let fixture = fixture_on(Arc::clone(&clock)).await;
    fixture.backend.notifying();
    let mut held = SessionRegistrations::default();
    let registered = with_sessions!(&fixture, |sessions| {
        sessions
            .register(&fixture.instance, &mut held, request(&[CREATE]))
            .await
            .expect("the registration is accepted")
    });
    held.grant_more(&registered.reg_id, 2)
        .expect("the Session holds it");
    let taken = queued_call(&fixture).await;
    let soon = Ts::try_from(clock.now().unix_micros() + 1_000_000).expect("the expiry is valid");
    for _ in 0..257 {
        queued_call_expiring_at(&fixture, |_policy| {}, soon).await;
    }
    clock
        .advance(Duration::from_secs(2))
        .expect("test time stays in range");
    fixture
        .backend
        .fail_after(FailingMethod::ClaimInvocations, 1, 1);

    let delivered = with_sessions!(&fixture, |sessions| {
        sessions
            .claim(&fixture.instance, &mut held, &registered.reg_id)
            .await
            .expect("the claim is answered")
    });

    let calls: Vec<CallId> = delivered
        .iter()
        .map(|invocation| invocation.attempt_ref.call_id)
        .collect();
    assert_eq!(
        calls,
        vec![taken],
        "the first claim took one and stopped at the bound; the second failed and the one taken is still delivered"
    );
}

#[tokio::test]
async fn a_turn_whose_later_claim_failed_having_taken_nothing_is_reported_failed_so_that_its_wake_goes_on()
 {
    let clock = backend_clock();
    let fixture = fixture_on(Arc::clone(&clock)).await;
    fixture.backend.notifying();
    let mut held = SessionRegistrations::default();
    let registered = with_sessions!(&fixture, |sessions| {
        sessions
            .register(&fixture.instance, &mut held, request(&[CREATE]))
            .await
            .expect("the registration is accepted")
    });
    held.grant_more(&registered.reg_id, 2)
        .expect("the Session holds it");
    let soon = Ts::try_from(clock.now().unix_micros() + 1_000_000).expect("the expiry is valid");
    for _ in 0..257 {
        queued_call_expiring_at(&fixture, |_policy| {}, soon).await;
    }
    clock
        .advance(Duration::from_secs(2))
        .expect("test time stays in range");
    fixture.backend.take_calls();
    fixture
        .backend
        .fail_after(FailingMethod::ClaimInvocations, 1, 1);

    let claims = with_sessions!(&fixture, |sessions| {
        claims_while_continuing(&sessions, &fixture, &mut held, &registered.reg_id).await
    });

    assert_eq!(
        (
            claims
                .iter()
                .map(|(answer, outcome)| (answer.is_ok(), outcome.clone()))
                .collect::<Vec<_>>(),
            claim_requests(&fixture).len()
        ),
        (
            vec![
                (true, ClaimOutcome::Unfinished),
                (false, ClaimOutcome::Failed)
            ],
            2
        ),
        "the first claim passed the entries up to the bound and took nothing; the second failed"
    );
}

/// A Session whose registration of two credits has `taken` queued first and 257 entries after it that its queue
/// expiry has passed, so that its claim takes `taken` and stops at the bound, and a claim that goes on from there
/// reaches the end.
async fn a_chain_of_two_claims() -> (Fixture, SessionRegistrations, RegId, CallId) {
    let clock = backend_clock();
    let fixture = fixture_on(Arc::clone(&clock)).await;
    fixture.backend.notifying();
    let mut held = SessionRegistrations::default();
    let registered = with_sessions!(&fixture, |sessions| {
        sessions
            .register(&fixture.instance, &mut held, request(&[CREATE]))
            .await
            .expect("the registration is accepted")
    });
    held.grant_more(&registered.reg_id, 2)
        .expect("the Session holds it");
    let taken = queued_call(&fixture).await;
    let soon = Ts::try_from(clock.now().unix_micros() + 1_000_000).expect("the expiry is valid");
    for _ in 0..257 {
        queued_call_expiring_at(&fixture, |_policy| {}, soon).await;
    }
    clock
        .advance(Duration::from_secs(2))
        .expect("test time stays in range");
    fixture.backend.take_calls();
    (fixture, held, registered.reg_id, taken)
}

/// The claim requests the Backend received, in order.
fn claim_requests_of(fixture: &Fixture) -> Vec<ClaimRequest> {
    fixture
        .backend
        .take_calls()
        .into_iter()
        .filter_map(|call| {
            if let FakeCall::ClaimInvocations(request) = call {
                Some(request)
            } else {
                None
            }
        })
        .collect()
}

#[tokio::test]
async fn a_claim_that_went_on_from_a_continuation_and_whose_answer_is_unknown_is_repeated_as_it_was_made()
 {
    for method in [FailingMethod::ClaimAnswerLost, FailingMethod::ClaimInternal] {
        let (fixture, mut held, reg_id, taken) = a_chain_of_two_claims().await;
        fixture.backend.fail_after(method, 1, 1);

        let delivered = with_sessions!(&fixture, |sessions| {
            sessions
                .claim(&fixture.instance, &mut held, &reg_id)
                .await
                .expect("the first claim delivers what it took")
        });
        with_sessions!(&fixture, |sessions| {
            sessions
                .claim(&fixture.instance, &mut held, &reg_id)
                .await
                .expect_err("the answer of the second claim is unknown")
        });
        let owed = held.unanswered_claims();
        let repeated = with_sessions!(&fixture, |sessions| {
            sessions
                .claim(&fixture.instance, &mut held, &reg_id)
                .await
                .expect("the repeat is answered")
        });

        let requests = claim_requests_of(&fixture);
        let [first, second, repeat] = requests.as_slice() else {
            panic!(
                "{method:?}: expected a fresh claim, the one that carries a continuation and its repeat, got {requests:?}"
            );
        };
        assert_eq!(
            (
                delivered
                    .iter()
                    .map(|invocation| invocation.attempt_ref.call_id)
                    .collect::<Vec<_>>(),
                owed,
                repeated,
                second.claim_id == repeat.claim_id,
                first.claim_id == second.claim_id,
                first.continuation.is_none(),
                second.continuation.is_some(),
                second.continuation == repeat.continuation,
                held.unanswered_claims(),
            ),
            (
                vec![taken],
                vec![reg_id],
                Vec::new(),
                true,
                false,
                true,
                true,
                true,
                Vec::new()
            ),
            "{method:?}: the claim whose answer is unknown is owed (which a Drain waits for) and repeated with its id and its continuation"
        );
    }
}

#[tokio::test]
async fn a_first_claim_that_is_the_repeat_of_one_that_stopped_goes_on_from_its_continuation() {
    let (fixture, mut held, reg_id, taken) = a_chain_of_two_claims().await;
    fixture.backend.fail(FailingMethod::ClaimAnswerLost, 1);
    with_sessions!(&fixture, |sessions| {
        sessions
            .claim(&fixture.instance, &mut held, &reg_id)
            .await
            .expect_err("the answer of the first claim was lost");
    });
    fixture.backend.take_calls();

    let delivered = with_sessions!(&fixture, |sessions| {
        sessions
            .claim_through(&fixture.instance, &mut held, &reg_id)
            .await
            .expect("the repeat is answered and the claims go on")
    });

    let requests = claim_requests_of(&fixture);
    let [repeat, onward] = requests.as_slice() else {
        panic!("expected the repeat of the first claim and one that goes on, got {requests:?}");
    };
    let replayed = fixture
        .backend
        .claim_invocations(repeat.clone())
        .await
        .expect("the first claim is still replayable");
    assert_eq!(
        (
            delivered
                .iter()
                .map(|invocation| invocation.attempt_ref.call_id)
                .collect::<Vec<_>>(),
            repeat.continuation.clone(),
            replayed.continuation.is_some(),
            onward.continuation.clone() == replayed.continuation,
        ),
        (vec![taken], None, true, true),
        "the repeat of the first claim answered stopped, so the claim after it carries the continuation it answered"
    );
}

#[tokio::test]
async fn what_a_claim_took_is_booked_on_the_session_when_the_claim_is_booked_so_the_end_of_the_session_reaches_it()
 {
    let (fixture, mut held, reg_id, taken) = a_chain_of_two_claims().await;

    with_sessions!(&fixture, |sessions| {
        sessions
            .claim(&fixture.instance, &mut held, &reg_id)
            .await
            .expect("the claim is answered")
    });

    let attempt = AttemptRef {
        call_id: taken,
        branch: Branch::Unicast,
        attempt: AttemptNumber::FIRST,
    };
    assert!(held.holds_attempt(&attempt));
}

#[tokio::test]
async fn a_claim_held_at_the_backend_delivers_what_was_queued_while_it_was_held_and_the_claim_before_it_its_own()
 {
    let (fixture, mut held, reg_id, taken) = a_chain_of_two_claims().await;
    let gate = fixture.backend.hold_claim_after(1);

    let first = with_sessions!(&fixture, |sessions| {
        sessions
            .claim(&fixture.instance, &mut held, &reg_id)
            .await
            .expect("the first claim is answered")
    });
    let (second, later) = with_sessions!(&fixture, |sessions| {
        let claim = sessions.claim(&fixture.instance, &mut held, &reg_id);
        tokio::pin!(claim);
        tokio::select! {
            () = gate.entered() => {}
            _ = &mut claim => panic!("the second claim was never held"),
        }
        let later = queued_call(&fixture).await;
        gate.release();
        (claim.await.expect("the second claim is answered"), later)
    });

    assert_eq!(
        (
            first
                .iter()
                .map(|invocation| invocation.attempt_ref.call_id)
                .collect::<Vec<_>>(),
            second
                .iter()
                .map(|invocation| invocation.attempt_ref.call_id)
                .collect::<Vec<_>>(),
        ),
        (vec![taken], vec![later]),
        "what the first claim took is delivered at once, and the call queued while the second was held with the second"
    );
}

#[tokio::test]
async fn a_replayed_claim_of_a_released_registration_that_stopped_at_the_bound_still_delivers_what_it_took()
 {
    let clock = backend_clock();
    let fixture = fixture_on(Arc::clone(&clock)).await;
    fixture.backend.notifying();
    let mut held = SessionRegistrations::default();
    let registered = with_sessions!(&fixture, |sessions| {
        sessions
            .register(&fixture.instance, &mut held, request(&[CREATE]))
            .await
            .expect("the registration is accepted")
    });
    held.grant_more(&registered.reg_id, 2)
        .expect("the Session holds it");
    let taken = queued_call(&fixture).await;
    let soon = Ts::try_from(clock.now().unix_micros() + 1_000_000).expect("the expiry is valid");
    for _ in 0..257 {
        queued_call_expiring_at(&fixture, |_policy| {}, soon).await;
    }
    clock
        .advance(Duration::from_secs(2))
        .expect("test time stays in range");
    fixture.backend.fail(FailingMethod::ClaimAnswerLost, 1);
    with_sessions!(&fixture, |sessions| {
        sessions
            .claim(&fixture.instance, &mut held, &registered.reg_id)
            .await
            .expect_err("the answer of the claim was lost");
    });
    fixture.backend.fail(FailingMethod::Deregister, 1);

    let (deregistered, delivered) = with_sessions!(&fixture, |sessions| {
        (
            sessions.deregister(&mut held, &registered.reg_id).await,
            sessions
                .claim(&fixture.instance, &mut held, &registered.reg_id)
                .await
                .expect("the repeat is answered and what it took is delivered"),
        )
    });

    assert!(
        matches!(deregistered, Err(RegistrationError::Backend(_))),
        "{deregistered:?}"
    );
    let calls: Vec<CallId> = delivered
        .iter()
        .map(|invocation| invocation.attempt_ref.call_id)
        .collect();
    assert_eq!(calls, vec![taken]);
    assert!(held.holds_attempt(&delivered[0].attempt_ref));
}

#[tokio::test]
async fn credits_granted_while_a_claim_is_in_flight_stay_when_the_claim_is_booked() {
    let (fixture, mut held, reg_id) = registered_behind(0, 2).await;

    let (begun, answered) = with_sessions!(&fixture, |sessions| {
        let begun = sessions
            .begin_claim(&fixture.instance, &mut held, &reg_id)
            .expect("the Session holds the registration")
            .expect("the registration has credits to claim with");
        assert_eq!(
            held.grant_more(&reg_id, 1),
            Ok(Granted {
                credits: 3,
                refused: 0
            })
        );
        let answered = sessions.ask_claim(&begun).await;
        (begun, answered)
    });
    let invocations = ResponderSessions::finish_claim(&mut held, &begun, answered)
        .expect("the registration is still held");

    assert_eq!(
        (begun.pending.max.get(), invocations.len()),
        (2, 1),
        "the claim asked for the credits it had when it began and took the one call queued"
    );
    assert_eq!(
        held.grant_more(&reg_id, 0),
        Ok(Granted {
            credits: 2,
            refused: 0
        }),
        "the three credits less the one the claim took"
    );
}

#[tokio::test]
async fn a_claim_booked_for_a_registration_given_up_meanwhile_delivers_what_it_took() {
    let (fixture, mut held, reg_id) = registered_behind(0, 2).await;
    let begun = with_sessions!(&fixture, |sessions| {
        sessions
            .begin_claim(&fixture.instance, &mut held, &reg_id)
            .expect("the Session holds the registration")
            .expect("the registration has credits to claim with")
    });
    held.release(&reg_id).expect("the Session holds it");
    let answered = with_sessions!(&fixture, |sessions| { sessions.ask_claim(&begun).await });

    let invocations = ResponderSessions::finish_claim(&mut held, &begun, answered)
        .expect("what the Backend assigned to the Session is booked whether or not its registration was given up");

    assert_eq!(invocations.len(), 1);
    assert!(
        held.holds_attempt(&invocations[0].attempt_ref),
        "the attempt is the Session's, re-homed, so that its stop reaches the responder"
    );
    assert_eq!(held.count(), 0, "the registration itself is gone");
    assert_eq!(held.claim_targets(), Vec::<RegId>::new());
}

#[tokio::test]
async fn a_claim_whose_answer_was_lost_for_a_registration_given_up_meanwhile_is_still_owed_its_repeat()
 {
    let (fixture, mut held, reg_id) = registered_behind(0, 2).await;
    let begun = with_sessions!(&fixture, |sessions| {
        sessions
            .begin_claim(&fixture.instance, &mut held, &reg_id)
            .expect("the Session holds the registration")
            .expect("the registration has credits to claim with")
    });
    held.release(&reg_id).expect("the Session holds it");

    let booked = ResponderSessions::finish_claim(
        &mut held,
        &begun,
        Err(BackendError::Ambiguous {
            source: "the connection broke".into(),
        }),
    );

    assert!(
        matches!(booked, Err(RegistrationError::Backend(_))),
        "{booked:?}"
    );
    assert_eq!(held.unanswered_claims(), vec![reg_id]);
}

#[tokio::test]
async fn a_claim_that_took_nothing_for_a_registration_given_up_meanwhile_leaves_nothing_of_it() {
    let (fixture, mut held, reg_id) = registered_behind(0, 2).await;
    let begun = with_sessions!(&fixture, |sessions| {
        sessions
            .begin_claim(&fixture.instance, &mut held, &reg_id)
            .expect("the Session holds the registration")
            .expect("the registration has credits to claim with")
    });
    held.release(&reg_id).expect("the Session holds it");

    let booked = ResponderSessions::finish_claim(
        &mut held,
        &begun,
        Err(BackendError::Conflict {
            detail: "the backend is out of step".to_owned(),
        }),
    );

    assert!(
        matches!(booked, Err(RegistrationError::Backend(_))),
        "{booked:?}"
    );
    assert_eq!(held.claim_targets(), Vec::<RegId>::new());
    assert_eq!(held.unanswered_claims(), Vec::<RegId>::new());
}

#[tokio::test]
async fn a_second_claim_of_a_registration_whose_claim_is_in_flight_is_refused_until_the_first_is_booked()
 {
    let (fixture, mut held, reg_id) = registered_behind(0, 2).await;
    let first = with_sessions!(&fixture, |sessions| {
        sessions
            .begin_claim(&fixture.instance, &mut held, &reg_id)
            .expect("the Session holds the registration")
            .expect("the registration has credits to claim with")
    });

    let second = with_sessions!(&fixture, |sessions| {
        sessions.begin_claim(&fixture.instance, &mut held, &reg_id)
    });

    assert_eq!(
        second.err().map(|error| error.to_string()),
        Some(format!(
            "the claim of registration {reg_id} is already in flight"
        )),
        "two claims of one registration would carry one claim id, which the Backend replays"
    );
    let answered = with_sessions!(&fixture, |sessions| { sessions.ask_claim(&first).await });
    ResponderSessions::finish_claim(&mut held, &first, answered).expect("the first is booked");
    let third = with_sessions!(&fixture, |sessions| {
        sessions.begin_claim(&fixture.instance, &mut held, &reg_id)
    })
    .expect("the registration is held");
    assert!(
        third.is_none_or(|next| next.pending.claim_id != first.pending.claim_id),
        "a claim begun after the first was booked is a new claim"
    );
}

#[tokio::test]
async fn a_claim_with_no_credit_to_make_ends_where_it_began() {
    let (fixture, mut held, reg_id) = registered_behind(0, 0).await;

    let begun = with_sessions!(&fixture, |sessions| {
        sessions.begin_claim(&fixture.instance, &mut held, &reg_id)
    });

    assert!(
        matches!(begun, Ok(None)),
        "no credit and no claim to repeat is nothing to ask: {begun:?}"
    );
}

#[tokio::test]
async fn a_claim_for_a_registration_the_session_does_not_hold_is_refused_as_unknown() {
    let fixture = fixture().await;
    let mut held = SessionRegistrations::default();
    let unknown = RegId::generate();

    let begun = with_sessions!(&fixture, |sessions| {
        sessions.begin_claim(&fixture.instance, &mut held, &unknown)
    });

    assert!(
        matches!(
            begun,
            Err(RegistrationError::UnknownRegistration(UnknownRegistration { reg_id })) if reg_id == unknown
        ),
        "{begun:?}"
    );
}

#[tokio::test]
async fn a_result_refused_as_final_frees_its_attempt_in_the_session_as_the_responder_forgets_it() {
    let call_id = CallId::generate();
    let refusals = [
        (
            "a Backend refusal that repeating cannot change",
            ResultRefused::Backend(BackendError::Invalid {
                detail: "the result is malformed".to_owned(),
            }),
        ),
        (
            "a Backend failure that is no one's to repeat",
            ResultRefused::Backend(BackendError::Internal {
                source: "a script failed".into(),
            }),
        ),
        (
            "a record no node can complete",
            ResultRefused::Unreadable(UnreadableRecord::NoPolicySnapshot { call_id }),
        ),
    ];
    for (case, refusal) in refusals {
        let mut running = running().await;
        assert_eq!(
            refusal.ack(),
            ResultAck::FINAL,
            "{case}: the responder forgets the attempt"
        );

        ResponderSessions::book_result(&mut running.held, &running.attempt, &Err(refusal));

        assert!(
            !running.held.holds_attempt(&running.attempt),
            "{case}: the attempt is not the Session's any more"
        );
    }
}

#[tokio::test]
async fn a_result_the_node_could_not_check_leaves_its_attempt_running_in_the_session() {
    let mut running = running().await;
    let recorded = Err(ResultRefused::SchemaUnavailable {
        call_id: running.call_id,
    });

    ResponderSessions::book_result(&mut running.held, &running.attempt, &recorded);

    assert!(
        running.held.holds_attempt(&running.attempt),
        "a result to be delivered again is still the Session's attempt"
    );
}

#[tokio::test]
async fn a_result_the_backend_could_not_record_leaves_its_attempt_running_in_the_session() {
    let mut running = running().await;
    let recorded = Err(ResultRefused::Backend(BackendError::Ambiguous {
        source: "the connection broke".into(),
    }));

    ResponderSessions::book_result(&mut running.held, &running.attempt, &recorded);

    assert!(
        running.held.holds_attempt(&running.attempt),
        "a result to be sent again is still the Session's attempt"
    );
}

#[tokio::test]
async fn a_claim_answered_after_its_registration_was_given_up_and_taken_again_delivers_nothing_the_new_one_has_no_credit_for()
 {
    let (fixture, mut held, reg_id) = registered_behind(0, 2).await;
    let begun = with_sessions!(&fixture, |sessions| {
        sessions
            .begin_claim(&fixture.instance, &mut held, &reg_id)
            .expect("the Session holds the registration")
            .expect("the registration has credits to claim with")
    });
    held.release(&reg_id).expect("the Session holds it");
    held.hold(
        reg_id,
        Capacity::new(2, &CapsConfig::default()).expect("within the cap"),
    );
    let answered = with_sessions!(&fixture, |sessions| { sessions.ask_claim(&begun).await });

    let invocations = ResponderSessions::finish_claim(&mut held, &begun, answered)
        .expect("the registration is held again");

    assert!(
        invocations.is_empty(),
        "the responder granted the new registration nothing: {invocations:?}"
    );
    assert_eq!(held.unanswered_claims(), Vec::<RegId>::new());
}
