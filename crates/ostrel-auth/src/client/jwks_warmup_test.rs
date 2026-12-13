use std::future::Future;
use std::pin::{Pin, pin};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use ostrel_config::{CelExpression, ConfigDuration, SigningAlgorithm, TokenIssuer};
use serde_json::json;

use super::*;
use crate::cel::{CelCompiler, CelLimits};
use crate::client::{Federation, HttpJwksFetcher, JwksRefreshPolicy, JwksSource};
use crate::test_support::{
    FakeFetcher, FakeTime, HeldIssuer, IssuerAnswer, TestKey, at, k8s_federation_entry,
};
use crate::token_issuers::{BearerToken, TokenIssuers};

/// How long a wait of a test may last before it fails; never part of a scenario.
const GRACE: Duration = Duration::from_secs(30);

async fn within<T>(what: &str, future: impl Future<Output = T>) -> T {
    tokio::time::timeout(GRACE, future)
        .await
        .unwrap_or_else(|_elapsed| panic!("timed out waiting for {what}"))
}

fn poll_once<F: Future>(future: Pin<&mut F>) -> Poll<F::Output> {
    future.poll(&mut Context::from_waker(Waker::noop()))
}

fn compiler() -> CelCompiler {
    CelCompiler::new(CelLimits::try_from(&ostrel_config::CelLimitsConfig::default()).unwrap())
}

fn policy() -> JwksRefreshPolicy {
    JwksRefreshPolicy::new(Duration::from_mins(10), Duration::from_secs(30)).unwrap()
}

fn trusted(base: &str) -> TokenIssuer {
    TokenIssuer {
        name: "corp".to_owned(),
        issuer: base.to_owned(),
        jwks_uri: Some(format!("{base}/keys")),
        audiences: vec!["ostrel-control".to_owned()],
        algorithms: vec![SigningAlgorithm::EdDsa],
        clock_skew: ConfigDuration::from_secs(30),
        attributes: [("subject".to_owned(), CelExpression::new("claims.sub"))].into(),
        required_attributes: Vec::new(),
    }
}

fn fetcher_of(issuer: &HeldIssuer) -> crate::client::FetchKeySet {
    HttpJwksFetcher::new(
        JwksSource {
            issuer: issuer.base.clone(),
            jwks_uri: Some(issuer.keys_url()),
            ca_certificate_pem: None,
            bearer_token_file: None,
        },
        Duration::from_hours(1),
    )
    .unwrap()
    .into_fetch_key_set()
}

fn issuers_of(held: &[&HeldIssuer]) -> TokenIssuers {
    TokenIssuers::new(
        held.iter()
            .map(|issuer| (trusted(&issuer.base), fetcher_of(issuer)))
            .collect(),
        &compiler(),
        policy(),
    )
    .unwrap()
}

fn keys() -> TestKey {
    TestKey::ed25519(7)
}

fn token_of(issuer: &HeldIssuer) -> BearerToken {
    BearerToken::new(keys().sign(
        &json!({"alg": "EdDSA", "kid": "k1"}),
        &json!({
            "iss": issuer.base, "sub": "ann", "aud": "ostrel-control",
            "iat": FakeTime::START, "exp": FakeTime::START + 600,
        }),
    ))
}

fn served(issuer: &HeldIssuer) {
    issuer.answer(HeldIssuer::keys_document(&keys(), "k1"));
}

fn unavailable(issuer: &HeldIssuer) {
    issuer.answer(IssuerAnswer::Unavailable);
}

#[tokio::test]
async fn an_issuer_that_answers_is_warmed_and_the_first_token_makes_no_fetch() {
    let issuer = HeldIssuer::start().await;
    let issuers = issuers_of(&[&issuer]);
    let time = FakeTime::new();
    let running = JwksWarmup::new(issuers.warmup_targets()).start(time.warmup_clock());

    within("the warm fetch", issuer.request_arrives()).await;
    served(&issuer);
    within("the warm-up to finish", running.finished()).await;
    let verified = issuers.verify(&token_of(&issuer), time.wall_now()).await;

    assert!(verified.is_ok(), "{verified:?}");
    assert_eq!(issuer.requests(), 1);
    assert_eq!(
        time.requested(),
        vec![REFRESH],
        "no wait but the one before the first refresh"
    );
}

#[tokio::test]
async fn a_failing_issuer_is_asked_again_at_its_wait_and_not_before() {
    let late = HeldIssuer::start().await;
    let early = HeldIssuer::start().await;
    let issuers = issuers_of(&[&late, &early]);
    let time = FakeTime::new();
    let running = JwksWarmup::new(issuers.warmup_targets()).start(time.warmup_clock());
    let wait = |millis| Duration::from_millis(millis);

    within(
        "the first fetch of the early issuer",
        early.request_arrives(),
    )
    .await;
    within("the first fetch of the late issuer", late.request_arrives()).await;
    unavailable(&early);
    within("the early issuer's wait", time.parked_until(wait(1000))).await;
    time.advance(wait(600));
    unavailable(&late);
    within("the late issuer's wait", time.parked_until(wait(1600))).await;

    time.advance(wait(400));
    within("the early issuer's retry", early.request_arrives()).await;
    assert_eq!(time.parked(), vec![wait(1600)]);
    assert_eq!((early.requests(), late.requests()), (2, 1));

    time.advance(wait(599));
    unavailable(&early);
    within(
        "the early issuer's second wait",
        time.parked_until(wait(3599)),
    )
    .await;
    assert_eq!(time.parked(), vec![wait(1600), wait(3599)]);
    assert_eq!((early.requests(), late.requests()), (2, 1));

    time.advance(wait(1));
    within("the late issuer's retry", late.request_arrives()).await;
    served(&late);
    served(&early);
    assert_eq!(late.requests(), 2);
    drop(running);
}

#[tokio::test]
async fn the_wait_between_attempts_doubles_up_to_its_cap() {
    let issuer = HeldIssuer::start().await;
    let issuers = issuers_of(&[&issuer]);
    let time = FakeTime::new();
    let running = JwksWarmup::new(issuers.warmup_targets()).start(time.warmup_clock());

    let expected: Vec<Duration> = [1, 2, 4, 8, 16, 32, 60, 60]
        .into_iter()
        .map(Duration::from_secs)
        .collect();
    for (attempt, wait) in expected.iter().enumerate() {
        within("an attempt", issuer.request_arrives()).await;
        unavailable(&issuer);
        within("a wait", time.waits_begun(attempt + 1)).await;
        time.advance(*wait);
    }
    within("the last attempt", issuer.request_arrives()).await;
    served(&issuer);
    within("the warm-up to finish", running.finished()).await;

    assert_eq!(
        time.requested(),
        [expected, vec![REFRESH]].concat(),
        "the waits between attempts, then the one before the first refresh"
    );
    assert_eq!(issuer.requests(), 9);
}

#[tokio::test]
async fn an_issuer_that_fails_does_not_keep_the_others_from_warming() {
    let live = HeldIssuer::start().await;
    let dead = HeldIssuer::start().await;
    let issuers = issuers_of(&[&live, &dead]);
    let time = FakeTime::new();
    let running = JwksWarmup::new(issuers.warmup_targets()).start(time.warmup_clock());

    within("the live fetch", live.request_arrives()).await;
    within("the dead fetch", dead.request_arrives()).await;
    served(&live);
    unavailable(&dead);
    within("the waits of both issuers", time.waits_begun(2)).await;
    let verified = issuers.verify(&token_of(&live), time.wall_now()).await;
    assert!(verified.is_ok(), "{verified:?}");
    assert_eq!(live.requests(), 1);
    let mut requested = time.requested();
    requested.sort();
    assert_eq!(
        requested,
        vec![FIRST_WARMUP_WAIT, REFRESH],
        "the dead issuer's retry and the live one's refresh"
    );

    time.advance(FIRST_WARMUP_WAIT);
    within("the dead issuer's retry", dead.request_arrives()).await;
    served(&dead);
    within("the warm-up to finish", running.finished()).await;
    assert_eq!((live.requests(), dead.requests()), (1, 2));
}

#[tokio::test]
async fn with_no_issuer_the_warm_up_fetches_nothing_and_ends() {
    let time = FakeTime::new();
    let warmup = JwksWarmup::new(Vec::new());
    assert!(warmup.is_empty());
    within(
        "the warm-up to finish",
        warmup.start(time.warmup_clock()).finished(),
    )
    .await;
    assert_eq!(time.requested(), Vec::<Duration>::new());
}

#[tokio::test]
async fn a_token_that_arrives_while_the_warm_fetch_is_held_shares_that_fetch() {
    let issuer = HeldIssuer::start().await;
    let issuers = issuers_of(&[&issuer]);
    let time = FakeTime::new();
    let running = JwksWarmup::new(issuers.warmup_targets()).start(time.warmup_clock());
    within("the warm fetch", issuer.request_arrives()).await;

    let token = token_of(&issuer);
    let mut verifying = pin!(issuers.verify(&token, time.wall_now()));
    assert!(poll_once(verifying.as_mut()).is_pending());
    served(&issuer);
    let verified = within("the token", verifying).await;

    assert!(verified.is_ok(), "{verified:?}");
    assert_eq!(issuer.requests(), 1);
    within("the warm-up to finish", running.finished()).await;
}

#[tokio::test]
async fn stopping_while_a_retry_waits_ends_the_task() {
    let issuer = HeldIssuer::start().await;
    let issuers = issuers_of(&[&issuer]);
    let time = FakeTime::new();
    let running = JwksWarmup::new(issuers.warmup_targets()).start(time.warmup_clock());
    within("the first fetch", issuer.request_arrives()).await;
    unavailable(&issuer);
    within("the wait", time.parked_until(FIRST_WARMUP_WAIT)).await;

    within("the task to end", running.stop()).await;
    within("the wait to be dropped", time.none_parked()).await;
    time.advance(FIRST_WARMUP_WAIT);

    assert_eq!(issuer.requests(), 1);
}

#[tokio::test]
async fn dropping_a_running_warm_up_ends_its_tasks_wherever_they_wait() {
    let issuer = HeldIssuer::start().await;
    let issuers = issuers_of(&[&issuer]);
    let time = FakeTime::new();
    let running = JwksWarmup::new(issuers.warmup_targets()).start(time.warmup_clock());
    within("the first fetch", issuer.request_arrives()).await;
    unavailable(&issuer);
    within("the wait", time.parked_until(FIRST_WARMUP_WAIT)).await;

    drop(running);
    within("the wait to be dropped", time.none_parked()).await;
    time.advance(FIRST_WARMUP_WAIT);

    assert_eq!(issuer.requests(), 1);
}

/// How long the keys of the issuers of these tests are fresh, which is how often the warm-up fetches them again.
const REFRESH: Duration = Duration::from_mins(10);

#[tokio::test]
async fn a_warmed_issuer_is_fetched_again_every_refresh_interval_with_no_token_arriving() {
    let issuer = HeldIssuer::start().await;
    let issuers = issuers_of(&[&issuer]);
    let time = FakeTime::new();
    let running = JwksWarmup::new(issuers.warmup_targets()).start(time.warmup_clock());
    within("the warm fetch", issuer.request_arrives()).await;
    served(&issuer);
    within("the warm-up to warm", running.finished()).await;
    within("the refresh wait", time.parked_until(REFRESH)).await;
    assert_eq!(issuer.requests(), 1);

    time.advance(REFRESH);
    within("the first refresh", issuer.request_arrives()).await;
    served(&issuer);
    within("the second refresh wait", time.parked_until(REFRESH * 2)).await;
    time.advance(REFRESH);
    within("the second refresh", issuer.request_arrives()).await;

    assert_eq!(issuer.requests(), 3);
    served(&issuer);
}

#[tokio::test]
async fn a_token_arriving_while_a_refresh_is_held_is_verified_by_the_keys_held_and_waits_on_no_fetch()
 {
    let issuer = HeldIssuer::start().await;
    let issuers = issuers_of(&[&issuer]);
    let time = FakeTime::new();
    let running = JwksWarmup::new(issuers.warmup_targets()).start(time.warmup_clock());
    within("the warm fetch", issuer.request_arrives()).await;
    served(&issuer);
    within("the warm-up to warm", running.finished()).await;
    within("the refresh wait", time.parked_until(REFRESH)).await;
    time.advance(REFRESH);
    within("the refresh", issuer.request_arrives()).await;

    let verified = within(
        "the token, which must not wait for the refresh",
        issuers.verify(&token_of(&issuer), time.wall_now()),
    )
    .await;

    assert!(verified.is_ok(), "{verified:?}");
    assert_eq!(issuer.requests(), 2);
    served(&issuer);
}

/// A token of `issuer` that is valid at every instant of the scenarios of the refresh.
fn token_valid_for_hours(issuer: &HeldIssuer) -> BearerToken {
    BearerToken::new(keys().sign(
        &json!({"alg": "EdDSA", "kid": "k1"}),
        &json!({
            "iss": issuer.base, "sub": "ann", "aud": "ostrel-control",
            "iat": FakeTime::START, "exp": FakeTime::START + 36_000,
        }),
    ))
}

#[tokio::test]
async fn a_token_makes_no_fetch_of_its_own_while_the_refresh_keeps_failing_past_the_refetch_interval()
 {
    let issuer = HeldIssuer::start().await;
    let issuers = issuers_of(&[&issuer]);
    let time = FakeTime::new();
    let running = JwksWarmup::new(issuers.warmup_targets()).start(time.warmup_clock());
    within("the warm fetch", issuer.request_arrives()).await;
    served(&issuer);
    within("the warm-up to warm", running.finished()).await;
    let mut instant = REFRESH;
    within("the refresh wait", time.parked_until(instant)).await;
    time.advance(REFRESH);
    for wait in [1, 2, 4, 8, 16].map(Duration::from_secs) {
        within("a refresh", issuer.request_arrives()).await;
        unavailable(&issuer);
        instant += wait;
        within("the wait after it", time.parked_until(instant)).await;
        time.advance(wait);
    }
    within("the sixth refresh", issuer.request_arrives()).await;
    unavailable(&issuer);
    within(
        "the wait after it",
        time.parked_until(instant + Duration::from_secs(32)),
    )
    .await;
    time.advance(Duration::from_secs(31));

    let verified = within(
        "a token, which must not wait for a fetch of its own",
        issuers.verify(&token_valid_for_hours(&issuer), time.wall_now()),
    )
    .await;

    assert!(verified.is_ok(), "{verified:?}");
    assert_eq!(issuer.requests(), 7);
}

#[tokio::test]
async fn once_the_warm_up_is_stopped_a_token_past_the_refresh_age_fetches_for_itself() {
    let issuer = HeldIssuer::start().await;
    let issuers = issuers_of(&[&issuer]);
    let time = FakeTime::new();
    let running = JwksWarmup::new(issuers.warmup_targets()).start(time.warmup_clock());
    within("the warm fetch", issuer.request_arrives()).await;
    served(&issuer);
    within("the warm-up to warm", running.finished()).await;
    within("the refresh wait", time.parked_until(REFRESH)).await;
    within("the warm-up to stop", running.stop()).await;
    time.advance(REFRESH);
    let token = token_valid_for_hours(&issuer);

    let (verified, ()) = within("the token", async {
        tokio::join!(issuers.verify(&token, time.wall_now()), async {
            issuer.request_arrives().await;
            served(&issuer);
        })
    })
    .await;

    assert!(verified.is_ok(), "{verified:?}");
    assert_eq!(issuer.requests(), 2);
}

/// The `issuer` of every error a test's code logs.
#[derive(Clone, Default)]
struct ErrorsLogged(Arc<Mutex<Vec<String>>>);

struct IssuerOf(Option<String>);

impl tracing::field::Visit for IssuerOf {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "issuer" {
            self.0 = Some(format!("{value:?}"));
        }
    }
}

impl tracing::Subscriber for ErrorsLogged {
    fn enabled(&self, _metadata: &tracing::Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        if *event.metadata().level() == tracing::Level::ERROR {
            let mut issuer = IssuerOf(None);
            event.record(&mut issuer);
            self.0
                .lock()
                .unwrap()
                .push(issuer.0.unwrap_or_else(|| "no issuer".to_owned()));
        }
    }

    fn enter(&self, _span: &tracing::span::Id) {}

    fn exit(&self, _span: &tracing::span::Id) {}
}

fn panicking_cache() -> Arc<JwksCache> {
    let fetch: crate::client::FetchKeySet = Arc::new(|| panic!("this fetcher panics"));
    Arc::new(JwksCache::new(fetch, policy()))
}

fn answering_cache(fetcher: &FakeFetcher) -> Arc<JwksCache> {
    Arc::new(JwksCache::new(fetcher.fetch_key_set(), policy()))
}

#[tokio::test]
async fn a_panic_in_one_issuers_warm_up_is_logged_once_and_holds_back_neither_the_others_nor_the_end()
 {
    let errors = ErrorsLogged::default();
    let _logging = tracing::subscriber::set_default(errors.clone());
    let live = FakeFetcher::answering(vec![Ok(keys().key_set("k1"))]);
    let time = FakeTime::new();

    within(
        "the warm-up to finish",
        JwksWarmup::new(vec![
            ("https://panics.example".to_owned(), panicking_cache()),
            ("https://live.example".to_owned(), answering_cache(&live)),
        ])
        .start(time.warmup_clock())
        .finished(),
    )
    .await;

    assert_eq!(live.fetches(), 1);
    assert_eq!(*errors.0.lock().unwrap(), vec!["https://panics.example"]);
}

#[tokio::test]
async fn stopping_a_warm_up_after_a_panic_returns_and_leaves_no_wait_behind() {
    let errors = ErrorsLogged::default();
    let _logging = tracing::subscriber::set_default(errors.clone());
    let failing = HeldIssuer::start().await;
    let issuers = issuers_of(&[&failing]);
    let time = FakeTime::new();
    let mut targets = issuers.warmup_targets();
    targets.push(("https://panics.example".to_owned(), panicking_cache()));
    let running = JwksWarmup::new(targets).start(time.warmup_clock());
    within("the first fetch", failing.request_arrives()).await;
    unavailable(&failing);
    within("the wait", time.parked_until(FIRST_WARMUP_WAIT)).await;

    within("the task to end", running.stop()).await;

    within("the wait to be dropped", time.none_parked()).await;
    assert_eq!(*errors.0.lock().unwrap(), vec!["https://panics.example"]);
}

#[tokio::test]
async fn the_issuers_of_a_federation_are_warmed_like_any_other() {
    let fetcher = FakeFetcher::answering(vec![Ok(keys().key_set("k1"))]);
    let federation = Federation::new(
        vec![(k8s_federation_entry(), fetcher.fetch_key_set())],
        &compiler(),
        policy(),
    )
    .unwrap();
    let time = FakeTime::new();

    within(
        "the warm-up to finish",
        JwksWarmup::new(federation.warmup_targets())
            .start(time.warmup_clock())
            .finished(),
    )
    .await;

    assert_eq!(fetcher.fetches(), 1);
}

#[tokio::test]
async fn the_fake_time_of_these_tests_completes_a_wait_only_once_advanced_to_its_instant_and_reports_it_while_awaited()
 {
    let time = FakeTime::new();
    let clock = time.warmup_clock();
    let mut waiting = pin!((clock.wait)(Duration::from_secs(5)));
    assert_eq!(time.parked(), Vec::<Duration>::new());

    assert!(poll_once(waiting.as_mut()).is_pending());
    assert_eq!(time.parked(), vec![Duration::from_secs(5)]);
    time.advance(Duration::from_secs(4));
    assert!(poll_once(waiting.as_mut()).is_pending());
    time.advance(Duration::from_secs(1));
    within("the wait", waiting).await;

    assert_eq!(time.wall_now(), at(FakeTime::START + 5));
    assert_eq!(time.parked(), Vec::<Duration>::new());
}
