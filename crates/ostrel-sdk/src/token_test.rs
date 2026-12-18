use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::SystemTime;

use tokio::time::{Duration, advance};

use super::*;
use crate::config::ClientSecret;

const ASSERTION_FILE: &str = "/var/run/secrets/ostrel/token";
const CLIENT: &str = "legacy-batch";

/// A token endpoint and an assertion file a test programs: what each fetch reads and answers, and what it was
/// asked.
#[derive(Default)]
struct FakeEndpoint {
    files: Mutex<BTreeMap<PathBuf, io::Result<Vec<u8>>>>,
    answers: Mutex<Vec<Result<EndpointAnswer, TokenError>>>,
    reads: Mutex<Vec<PathBuf>>,
    grants: Mutex<Vec<TokenForm>>,
}

impl FakeEndpoint {
    fn projecting(self, path: &str, assertion: &str) -> Self {
        self.reproject(path, assertion);
        self
    }

    fn projecting_bytes(self, path: &str, assertion: &[u8]) -> Self {
        self.files
            .lock()
            .expect("the test's own files")
            .insert(PathBuf::from(path), Ok(assertion.to_vec()));
        self
    }

    /// Replaces a projected assertion, as a platform does before the one it projected expires.
    fn reproject(&self, path: &str, assertion: &str) {
        self.files
            .lock()
            .expect("the test's own files")
            .insert(PathBuf::from(path), Ok(assertion.as_bytes().to_vec()));
    }

    fn refusing_to_read(self, path: &str, error: io::ErrorKind) -> Self {
        self.files
            .lock()
            .expect("the test's own files")
            .insert(PathBuf::from(path), Err(io::Error::from(error)));
        self
    }

    /// The answers the endpoint gives, in order; the last one is repeated once they run out.
    fn answering(self, answers: Vec<Result<EndpointAnswer, TokenError>>) -> Self {
        *self.answers.lock().expect("the test's own answers") = answers;
        self
    }

    fn issuing(self, token: &str, lifetime_seconds: u64) -> Self {
        self.answering(vec![Ok(issued(token, lifetime_seconds))])
    }

    fn grants(&self) -> Vec<TokenForm> {
        self.grants.lock().expect("the test's own grants").clone()
    }

    fn reads(&self) -> Vec<PathBuf> {
        self.reads.lock().expect("the test's own reads").clone()
    }

    fn source(self: Arc<Self>) -> TokenSource {
        let files = Arc::clone(&self);
        let endpoint = self;
        TokenSource {
            read_file: Arc::new(move |path| {
                let files = Arc::clone(&files);
                Box::pin(async move {
                    files
                        .reads
                        .lock()
                        .expect("the test's own reads")
                        .push(path.clone());
                    match files.files.lock().expect("the test's own files").get(&path) {
                        Some(Ok(contents)) => Ok(contents.clone()),
                        Some(Err(error)) => Err(io::Error::from(error.kind())),
                        None => Err(io::Error::from(io::ErrorKind::NotFound)),
                    }
                })
            }),
            ask: Arc::new(move |form| {
                let endpoint = Arc::clone(&endpoint);
                Box::pin(async move {
                    endpoint
                        .grants
                        .lock()
                        .expect("the test's own grants")
                        .push(form);
                    let mut answers = endpoint.answers.lock().expect("the test's own answers");
                    if answers.len() > 1 {
                        answers.remove(0)
                    } else {
                        answers
                            .first()
                            .cloned()
                            .unwrap_or(Err(TokenError::UnexpectedStatus { status: 503 }))
                    }
                })
            }),
        }
    }
}

fn issued(token: &str, lifetime_seconds: u64) -> EndpointAnswer {
    answered(
        200,
        &format!(
            r#"{{"access_token": "{token}", "token_type": "Bearer", "expires_in": {lifetime_seconds}}}"#
        ),
    )
}

fn answered(status: u16, body: &str) -> EndpointAnswer {
    EndpointAnswer {
        status,
        body: body.as_bytes().to_vec(),
    }
}

fn client_secret_credentials() -> Credentials {
    Credentials::ClientSecret {
        client_id: CLIENT.parse().expect("the test's own client id"),
        secret: ClientSecret::try_from("s3cr3t".to_owned()).expect("the test's own secret"),
    }
}

fn federated_credentials(client_id: Option<&str>) -> Credentials {
    Credentials::Federation {
        assertion_file: PathBuf::from(ASSERTION_FILE),
        client_id: client_id.map(|id| id.parse().expect("the test's own client id")),
    }
}

fn tokens(credentials: Credentials, endpoint: &Arc<FakeEndpoint>) -> ClientTokens {
    ClientTokens::new(credentials, Arc::clone(endpoint).source(), &Time::runtime())
}

fn fields(form: &TokenForm) -> Vec<(&'static str, String)> {
    form.fields().to_vec()
}

#[tokio::test(start_paused = true)]
async fn a_client_fetches_its_token_before_its_first_rpc() -> Result<(), TokenError> {
    let endpoint = Arc::new(FakeEndpoint::default().issuing("at-1", 900));
    let tokens = tokens(client_secret_credentials(), &endpoint);

    let token = tokens.token().await?;

    assert_eq!(token.expose(), "at-1");
    assert_eq!(endpoint.grants().len(), 1);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_client_keeps_its_token_until_two_thirds_of_its_lifetime_have_passed()
-> Result<(), TokenError> {
    let endpoint = Arc::new(
        FakeEndpoint::default().answering(vec![Ok(issued("at-1", 900)), Ok(issued("at-2", 900))]),
    );
    let tokens = tokens(client_secret_credentials(), &endpoint);

    assert_eq!(tokens.token().await?.expose(), "at-1");
    advance(Duration::from_secs(599)).await;
    assert_eq!(tokens.token().await?.expose(), "at-1", "599s of 900s");
    assert_eq!(endpoint.grants().len(), 1, "one fetch before two thirds");

    advance(Duration::from_secs(1)).await;
    assert_eq!(tokens.token().await?.expose(), "at-2", "600s of 900s");
    assert_eq!(endpoint.grants().len(), 2);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_renewed_token_is_kept_for_its_own_lifetime() -> Result<(), TokenError> {
    let endpoint = Arc::new(FakeEndpoint::default().answering(vec![
        Ok(issued("at-1", 900)),
        Ok(issued("at-2", 30)),
        Ok(issued("at-3", 30)),
    ]));
    let tokens = tokens(client_secret_credentials(), &endpoint);

    assert_eq!(tokens.token().await?.expose(), "at-1");
    advance(Duration::from_mins(10)).await;
    assert_eq!(tokens.token().await?.expose(), "at-2");
    advance(Duration::from_secs(19)).await;
    assert_eq!(tokens.token().await?.expose(), "at-2", "19s of 30s");
    advance(Duration::from_secs(1)).await;
    assert_eq!(tokens.token().await?.expose(), "at-3", "20s of 30s");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_federated_client_reads_its_assertion_at_every_fetch() -> Result<(), TokenError> {
    let endpoint = Arc::new(
        FakeEndpoint::default()
            .projecting(ASSERTION_FILE, "projected-1")
            .answering(vec![Ok(issued("at-1", 900)), Ok(issued("at-2", 900))]),
    );
    let tokens = tokens(federated_credentials(None), &endpoint);

    tokens.token().await?;
    endpoint.reproject(ASSERTION_FILE, "projected-2");
    advance(Duration::from_mins(10)).await;
    tokens.token().await?;

    assert_eq!(
        endpoint.reads(),
        vec![PathBuf::from(ASSERTION_FILE), PathBuf::from(ASSERTION_FILE)]
    );
    let grants = endpoint.grants();
    assert_eq!(
        fields(&grants[0]),
        vec![
            ("grant_type", "client_credentials".to_owned()),
            (
                "client_assertion_type",
                "urn:ietf:params:oauth:client-assertion-type:jwt-bearer".to_owned()
            ),
            ("client_assertion", "projected-1".to_owned()),
        ]
    );
    assert_eq!(
        fields(&grants[1]),
        vec![
            ("grant_type", "client_credentials".to_owned()),
            (
                "client_assertion_type",
                "urn:ietf:params:oauth:client-assertion-type:jwt-bearer".to_owned()
            ),
            ("client_assertion", "projected-2".to_owned()),
        ]
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_federated_client_that_names_itself_sends_its_client_id() -> Result<(), TokenError> {
    let endpoint = Arc::new(
        FakeEndpoint::default()
            .projecting(ASSERTION_FILE, "projected")
            .issuing("at-1", 900),
    );
    let tokens = tokens(federated_credentials(Some(CLIENT)), &endpoint);

    tokens.token().await?;

    assert_eq!(
        fields(&endpoint.grants()[0]),
        vec![
            ("grant_type", "client_credentials".to_owned()),
            (
                "client_assertion_type",
                "urn:ietf:params:oauth:client-assertion-type:jwt-bearer".to_owned()
            ),
            ("client_assertion", "projected".to_owned()),
            ("client_id", CLIENT.to_owned()),
        ]
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_client_with_a_secret_sends_its_id_and_its_secret() -> Result<(), TokenError> {
    let endpoint = Arc::new(FakeEndpoint::default().issuing("at-1", 900));
    let tokens = tokens(client_secret_credentials(), &endpoint);

    tokens.token().await?;

    assert_eq!(
        fields(&endpoint.grants()[0]),
        vec![
            ("grant_type", "client_credentials".to_owned()),
            ("client_id", CLIENT.to_owned()),
            ("client_secret", "s3cr3t".to_owned()),
        ]
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_grant_prints_the_fields_it_carries_and_none_of_their_values() -> Result<(), TokenError> {
    let endpoint = Arc::new(FakeEndpoint::default().issuing("at-1", 900));
    let tokens = tokens(client_secret_credentials(), &endpoint);

    tokens.token().await?;

    let printed = format!("{:?}", endpoint.grants()[0]);
    assert_eq!(
        printed,
        "TokenForm([\"grant_type\", \"client_id\", \"client_secret\"])"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn an_assertion_that_cannot_be_read_is_reported_with_the_file_it_was_read_from() {
    let endpoint = Arc::new(
        FakeEndpoint::default()
            .refusing_to_read(ASSERTION_FILE, io::ErrorKind::PermissionDenied)
            .issuing("at-1", 900),
    );
    let tokens = tokens(federated_credentials(None), &endpoint);

    let refused = tokens
        .token()
        .await
        .expect_err("the assertion is unreadable");

    assert_eq!(
        refused.to_string(),
        "cannot read the client assertion from `/var/run/secrets/ostrel/token`: \
         permission denied"
    );
    assert_eq!(endpoint.grants().len(), 0, "nothing is sent");
}

#[tokio::test(start_paused = true)]
async fn an_assertion_that_is_not_yet_projected_is_reported_with_the_reason_it_was_not_read() {
    let endpoint = Arc::new(FakeEndpoint::default().issuing("at-1", 900));
    let tokens = tokens(federated_credentials(None), &endpoint);

    let refused = tokens.token().await.expect_err("nothing is projected");

    assert_eq!(
        refused,
        TokenError::AssertionUnreadable {
            path: PathBuf::from(ASSERTION_FILE),
            kind: io::ErrorKind::NotFound
        }
    );
    assert_eq!(
        refused.to_string(),
        "cannot read the client assertion from `/var/run/secrets/ostrel/token`: \
         entity not found"
    );
}

#[tokio::test(start_paused = true)]
async fn an_assertion_that_is_not_text_is_reported_as_such() {
    let endpoint = Arc::new(
        FakeEndpoint::default()
            .projecting_bytes(ASSERTION_FILE, &[0xff, 0xfe])
            .issuing("at-1", 900),
    );
    let tokens = tokens(federated_credentials(None), &endpoint);

    let refused = tokens.token().await.expect_err("the assertion is not text");

    assert_eq!(
        refused,
        TokenError::AssertionNotText {
            path: PathBuf::from(ASSERTION_FILE)
        }
    );
    assert_eq!(
        refused.to_string(),
        "the client assertion in `/var/run/secrets/ostrel/token` is not text"
    );
    assert_eq!(endpoint.grants().len(), 0, "nothing is sent");
}

#[tokio::test(start_paused = true)]
async fn an_assertion_that_is_empty_is_reported() {
    let endpoint = Arc::new(
        FakeEndpoint::default()
            .projecting(ASSERTION_FILE, "")
            .issuing("at-1", 900),
    );
    let tokens = tokens(federated_credentials(None), &endpoint);

    let refused = tokens.token().await.expect_err("the assertion is empty");

    assert_eq!(
        refused.to_string(),
        "the client assertion in `/var/run/secrets/ostrel/token` is empty"
    );
    assert_eq!(endpoint.grants().len(), 0, "nothing is sent");
}

#[tokio::test(start_paused = true)]
async fn credentials_the_endpoint_refuses_are_reported_with_its_reason() {
    let endpoint = Arc::new(FakeEndpoint::default().answering(vec![Ok(answered(
        401,
        r#"{"error": "invalid_client", "error_description": "the client is unknown"}"#,
    ))]));
    let tokens = tokens(client_secret_credentials(), &endpoint);

    let refused = tokens
        .token()
        .await
        .expect_err("the credentials are refused");

    assert_eq!(
        refused.to_string(),
        "the token endpoint refused the client's credentials: invalid_client: the client is unknown"
    );
}

#[tokio::test(start_paused = true)]
async fn a_refusal_without_a_description_is_reported_by_its_error_alone() {
    let endpoint = Arc::new(
        FakeEndpoint::default()
            .answering(vec![Ok(answered(400, r#"{"error": "invalid_request"}"#))]),
    );
    let tokens = tokens(client_secret_credentials(), &endpoint);

    let refused = tokens.token().await.expect_err("the request is refused");

    assert_eq!(
        refused.to_string(),
        "the token endpoint refused the client's credentials: invalid_request"
    );
}

#[tokio::test(start_paused = true)]
async fn a_refusal_that_names_no_error_is_reported_by_its_status() {
    let endpoint =
        Arc::new(FakeEndpoint::default().answering(vec![Ok(answered(400, "Bad Request"))]));
    let tokens = tokens(client_secret_credentials(), &endpoint);

    let refused = tokens.token().await.expect_err("the request is refused");

    assert_eq!(
        refused,
        TokenError::UnexpectedStatus { status: 400 },
        "{refused}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_status_that_is_no_token_answer_is_reported() {
    let endpoint =
        Arc::new(FakeEndpoint::default().answering(vec![Ok(answered(503, "Service Unavailable"))]));
    let tokens = tokens(client_secret_credentials(), &endpoint);

    let refused = tokens.token().await.expect_err("503 issues no token");

    assert_eq!(refused, TokenError::UnexpectedStatus { status: 503 });
    assert_eq!(
        refused.to_string(),
        "the token endpoint answered 503, which is no token response"
    );
}

#[tokio::test(start_paused = true)]
async fn an_answer_the_sdk_cannot_read_is_reported_without_quoting_it() {
    let endpoint =
        Arc::new(FakeEndpoint::default().answering(vec![Ok(answered(200, "at-1 is the token"))]));
    let tokens = tokens(client_secret_credentials(), &endpoint);

    let refused = tokens.token().await.expect_err("the answer is unreadable");

    assert_eq!(
        refused,
        TokenError::Malformed(MalformedTokenResponse::Unreadable)
    );
    assert_eq!(
        refused.to_string(),
        "the token endpoint's answer is no token response: it cannot be read as one"
    );
    assert!(
        !refused.to_string().contains("at-1"),
        "an answer holds a token, so its text never reaches an error: {refused}"
    );
}

#[tokio::test(start_paused = true)]
async fn an_answer_with_no_access_token_is_reported() {
    let endpoint = Arc::new(
        FakeEndpoint::default().answering(vec![Ok(answered(200, r#"{"expires_in": 900}"#))]),
    );
    let tokens = tokens(client_secret_credentials(), &endpoint);

    assert_eq!(
        tokens.token().await.expect_err("there is no token"),
        TokenError::Malformed(MalformedTokenResponse::NoAccessToken)
    );
}

#[tokio::test(start_paused = true)]
async fn an_answer_with_an_empty_access_token_is_reported() {
    let endpoint = Arc::new(FakeEndpoint::default().answering(vec![Ok(answered(
        200,
        r#"{"access_token": "", "expires_in": 900}"#,
    ))]));
    let tokens = tokens(client_secret_credentials(), &endpoint);

    assert_eq!(
        tokens.token().await.expect_err("the token is empty"),
        TokenError::Malformed(MalformedTokenResponse::EmptyAccessToken)
    );
}

#[tokio::test(start_paused = true)]
async fn an_answer_that_says_nothing_about_a_lifetime_is_reported() {
    let endpoint = Arc::new(
        FakeEndpoint::default().answering(vec![Ok(answered(200, r#"{"access_token": "at-1"}"#))]),
    );
    let tokens = tokens(client_secret_credentials(), &endpoint);

    assert_eq!(
        tokens
            .token()
            .await
            .expect_err("nothing says when to renew"),
        TokenError::Malformed(MalformedTokenResponse::NoLifetime)
    );
}

#[tokio::test(start_paused = true)]
async fn an_answer_whose_token_lives_for_no_time_is_reported() {
    let endpoint = Arc::new(FakeEndpoint::default().answering(vec![Ok(answered(
        200,
        r#"{"access_token": "at-1", "expires_in": 0}"#,
    ))]));
    let tokens = tokens(client_secret_credentials(), &endpoint);

    assert_eq!(
        tokens.token().await.expect_err("the token is expired"),
        TokenError::Malformed(MalformedTokenResponse::ZeroLifetime)
    );
}

#[tokio::test(start_paused = true)]
async fn an_answer_carrying_more_than_a_token_response_needs_is_accepted() -> Result<(), TokenError>
{
    let endpoint = Arc::new(FakeEndpoint::default().answering(vec![Ok(answered(
        200,
        r#"{"access_token": "at-1", "token_type": "Bearer", "expires_in": 900, "scope": "all"}"#,
    ))]));
    let tokens = tokens(client_secret_credentials(), &endpoint);

    assert_eq!(tokens.token().await?.expose(), "at-1");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn an_unreachable_token_endpoint_is_reported() {
    let endpoint = Arc::new(FakeEndpoint::default().answering(vec![Err(
        TokenError::endpoint_unreachable(io::Error::from(io::ErrorKind::ConnectionRefused)),
    )]));
    let tokens = tokens(client_secret_credentials(), &endpoint);

    let refused = tokens
        .token()
        .await
        .expect_err("the endpoint is unreachable");

    assert_eq!(
        refused.to_string(),
        "the token endpoint cannot be reached: connection refused"
    );
}

#[tokio::test(start_paused = true)]
async fn renewing_a_token_makes_the_next_ask_fetch_one() -> Result<(), TokenError> {
    let endpoint = Arc::new(
        FakeEndpoint::default().answering(vec![Ok(issued("at-1", 900)), Ok(issued("at-2", 900))]),
    );
    let tokens = tokens(client_secret_credentials(), &endpoint);

    assert_eq!(tokens.token().await?.expose(), "at-1");
    tokens.renew();

    assert_eq!(tokens.token().await?.expose(), "at-2");
    assert_eq!(endpoint.grants().len(), 2);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn an_access_token_never_prints_itself() -> Result<(), TokenError> {
    let endpoint = Arc::new(FakeEndpoint::default().issuing("at-1", 900));
    let tokens = tokens(client_secret_credentials(), &endpoint);

    let token = tokens.token().await?;

    assert_eq!(format!("{token:?}"), "AccessToken(<redacted>)");
    Ok(())
}

#[test]
fn a_token_is_renewed_once_two_thirds_of_its_lifetime_have_passed() {
    assert_eq!(
        renew_after(Duration::from_mins(15)),
        Duration::from_mins(10)
    );
    assert_eq!(renew_after(Duration::from_secs(3)), Duration::from_secs(2));
    assert_eq!(
        renew_after(Duration::from_secs(1)),
        Duration::from_nanos(666_666_666)
    );
    assert_eq!(renew_after(Duration::ZERO), Duration::ZERO);
    assert_eq!(
        renew_after(Duration::MAX),
        Duration::new(12_297_829_382_473_034_410, 666_666_666),
        "the longest lifetime has a renewal point of its own rather than overflowing"
    );
}

#[test]
fn only_an_endpoint_that_could_not_be_reached_or_that_failed_on_its_side_is_worth_asking_again() {
    let transient = [
        TokenError::endpoint_unreachable("connection reset"),
        TokenError::UnexpectedStatus { status: 500 },
        TokenError::UnexpectedStatus { status: 503 },
    ];
    let final_ = [
        TokenError::UnexpectedStatus { status: 499 },
        TokenError::UnexpectedStatus { status: 302 },
        TokenError::Refused {
            detail: "invalid_client".to_owned(),
        },
        TokenError::AssertionEmpty {
            path: PathBuf::from("/var/run/secrets/ostrel/token"),
        },
        TokenError::AssertionNotText {
            path: PathBuf::from("/var/run/secrets/ostrel/token"),
        },
        TokenError::AssertionUnreadable {
            path: PathBuf::from("/var/run/secrets/ostrel/token"),
            kind: io::ErrorKind::NotFound,
        },
        TokenError::Malformed(MalformedTokenResponse::NoAccessToken),
    ];

    for error in transient {
        assert!(error.is_transient(), "{error} is worth another ask");
    }
    for error in final_ {
        assert!(!error.is_transient(), "{error} is not worth another ask");
    }
}

/// A wall clock a test moves.
struct SetClock(Mutex<SystemTime>);

impl SetClock {
    fn at_the_epoch() -> Arc<Self> {
        Arc::new(Self(Mutex::new(SystemTime::UNIX_EPOCH)))
    }

    fn moves_by(&self, by: Duration) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) += by;
    }

    fn moves_back_by(&self, by: Duration) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) -= by;
    }

    fn time(self: &Arc<Self>) -> Time {
        let clock = Arc::clone(self);
        Time::runtime().with_wall(move || *clock.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

fn tokens_on(clock: &Arc<SetClock>, endpoint: &Arc<FakeEndpoint>) -> ClientTokens {
    ClientTokens::new(
        client_secret_credentials(),
        Arc::clone(endpoint).source(),
        &clock.time(),
    )
}

#[tokio::test(start_paused = true)]
async fn a_client_on_a_given_clock_renews_when_that_clock_says_two_thirds_of_the_lifetime_have_passed()
-> Result<(), TokenError> {
    let endpoint = Arc::new(
        FakeEndpoint::default().answering(vec![Ok(issued("at-1", 900)), Ok(issued("at-2", 900))]),
    );
    let clock = SetClock::at_the_epoch();
    let tokens = tokens_on(&clock, &endpoint);

    assert_eq!(tokens.token().await?.expose(), "at-1");
    clock.moves_by(Duration::from_secs(599));
    assert_eq!(tokens.token().await?.expose(), "at-1", "599s of 900s");
    assert_eq!(endpoint.grants().len(), 1);

    clock.moves_by(Duration::from_secs(1));
    assert_eq!(tokens.token().await?.expose(), "at-2", "600s of 900s");
    assert_eq!(endpoint.grants().len(), 2);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_client_on_a_given_clock_ignores_the_time_that_passes_on_the_runtimes_clock()
-> Result<(), TokenError> {
    let endpoint = Arc::new(FakeEndpoint::default().issuing("at-1", 900));
    let clock = SetClock::at_the_epoch();
    let tokens = tokens_on(&clock, &endpoint);

    assert_eq!(tokens.token().await?.expose(), "at-1");
    advance(Duration::from_hours(2)).await;

    assert_eq!(
        tokens.token().await?.expose(),
        "at-1",
        "the clock never moved"
    );
    assert_eq!(endpoint.grants().len(), 1);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_given_clock_that_steps_back_keeps_the_token_it_holds() -> Result<(), TokenError> {
    let endpoint = Arc::new(FakeEndpoint::default().issuing("at-1", 900));
    let clock = SetClock::at_the_epoch();
    clock.moves_by(Duration::from_hours(3));
    let tokens = tokens_on(&clock, &endpoint);

    assert_eq!(tokens.token().await?.expose(), "at-1");
    clock.moves_back_by(Duration::from_hours(1));

    assert_eq!(tokens.token().await?.expose(), "at-1");
    assert_eq!(endpoint.grants().len(), 1);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_token_fetched_on_a_given_clock_is_kept_for_its_own_lifetime_from_that_clocks_reading()
-> Result<(), TokenError> {
    let endpoint = Arc::new(FakeEndpoint::default().answering(vec![
        Ok(issued("at-1", 900)),
        Ok(issued("at-2", 30)),
        Ok(issued("at-3", 30)),
    ]));
    let clock = SetClock::at_the_epoch();
    let tokens = tokens_on(&clock, &endpoint);

    assert_eq!(tokens.token().await?.expose(), "at-1");
    clock.moves_by(Duration::from_mins(10));
    assert_eq!(tokens.token().await?.expose(), "at-2");
    clock.moves_by(Duration::from_secs(19));
    assert_eq!(tokens.token().await?.expose(), "at-2", "19s of 30s");
    clock.moves_by(Duration::from_secs(1));
    assert_eq!(tokens.token().await?.expose(), "at-3", "20s of 30s");
    Ok(())
}

mod on_a_time_source {
    use super::*;
    use crate::manual_time::ManualTime;

    #[tokio::test]
    async fn a_client_on_a_time_source_renews_when_the_source_has_counted_two_thirds_of_the_lifetime()
    -> Result<(), TokenError> {
        let endpoint = Arc::new(
            FakeEndpoint::default()
                .answering(vec![Ok(issued("at-1", 900)), Ok(issued("at-2", 900))]),
        );
        let manual = ManualTime::new();
        let tokens = ClientTokens::new(
            client_secret_credentials(),
            Arc::clone(&endpoint).source(),
            &manual.time(),
        );

        assert_eq!(tokens.token().await?.expose(), "at-1");
        manual.advance(Duration::from_secs(600).saturating_sub(Duration::from_nanos(1)));
        assert_eq!(
            tokens.token().await?.expose(),
            "at-1",
            "one nanosecond short of 600s"
        );
        assert_eq!(endpoint.grants().len(), 1);

        manual.advance(Duration::from_nanos(1));
        assert_eq!(tokens.token().await?.expose(), "at-2", "600s of 900s");
        assert_eq!(endpoint.grants().len(), 2);
        Ok(())
    }

    #[tokio::test]
    async fn a_client_on_a_time_source_with_a_given_wall_reading_renews_by_that_reading_alone()
    -> Result<(), TokenError> {
        let endpoint = Arc::new(
            FakeEndpoint::default()
                .answering(vec![Ok(issued("at-1", 900)), Ok(issued("at-2", 900))]),
        );
        let manual = ManualTime::new();
        let clock = SetClock::at_the_epoch();
        let time = manual.time().with_wall({
            let clock = Arc::clone(&clock);
            move || *clock.0.lock().unwrap_or_else(PoisonError::into_inner)
        });
        let tokens = ClientTokens::new(
            client_secret_credentials(),
            Arc::clone(&endpoint).source(),
            &time,
        );

        assert_eq!(tokens.token().await?.expose(), "at-1");
        manual.advance(Duration::from_secs(3_600));
        assert_eq!(
            tokens.token().await?.expose(),
            "at-1",
            "the source counted an hour and the wall reading did not move"
        );
        clock.moves_by(Duration::from_secs(600));
        assert_eq!(tokens.token().await?.expose(), "at-2");
        Ok(())
    }
}

const TOKEN_ENDPOINT: &str = "https://ostrel.internal.acme.com/oauth2/token";
const SIGNED_AT: u64 = 1_800_000_000;

fn signing_key_jwk() -> String {
    use base64::Engine as _;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use ring::signature::{Ed25519KeyPair, KeyPair};

    let pair = Ed25519KeyPair::from_seed_unchecked(&[5; 32]).expect("a seed of 32 bytes is a key");
    serde_json::json!({
        "kty": "OKP", "crv": "Ed25519", "kid": "pk-1",
        "x": URL_SAFE_NO_PAD.encode(pair.public_key().as_ref()),
        "d": URL_SAFE_NO_PAD.encode([5u8; 32]),
    })
    .to_string()
}

fn private_key_credentials() -> Credentials {
    Credentials::PrivateKeyJwt {
        client_id: CLIENT.parse().expect("the test's own client id"),
        key: crate::assertion::PrivateKey::from_jwk(&signing_key_jwk())
            .expect("the test's own key is usable"),
    }
}

fn signing_tokens(clock: &Arc<SetClock>, endpoint: &Arc<FakeEndpoint>) -> ClientTokens {
    ClientTokens::new(
        private_key_credentials(),
        Arc::clone(endpoint).source(),
        &clock.time(),
    )
    .with_token_endpoint(TOKEN_ENDPOINT.parse().expect("the test's own endpoint"))
}

fn claims_of(form: &TokenForm) -> serde_json::Value {
    use base64::Engine as _;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;

    let assertion = &form
        .fields()
        .iter()
        .find(|(name, _value)| *name == "client_assertion")
        .expect("the grant carries an assertion")
        .1;
    let claims = assertion
        .split('.')
        .nth(1)
        .expect("a compact JWS has claims");
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(claims).expect("base64url claims"))
        .expect("JSON claims")
}

#[tokio::test(start_paused = true)]
async fn a_private_key_client_presents_an_assertion_it_signed_naming_itself_and_the_token_endpoint()
-> Result<(), TokenError> {
    let endpoint = Arc::new(FakeEndpoint::default().issuing("at-1", 900));
    let clock = SetClock::at_the_epoch();
    clock.moves_by(Duration::from_secs(SIGNED_AT));

    signing_tokens(&clock, &endpoint).token().await?;

    let grants = endpoint.grants();
    let [grant] = grants.as_slice() else {
        panic!("one grant, not {}", grants.len());
    };
    let names: Vec<_> = grant.fields().iter().map(|(name, _value)| *name).collect();
    assert_eq!(
        names,
        [
            "grant_type",
            "client_assertion_type",
            "client_assertion",
            "client_id"
        ]
    );
    assert_eq!(fields(grant)[0].1, "client_credentials");
    assert_eq!(
        fields(grant)[1].1,
        "urn:ietf:params:oauth:client-assertion-type:jwt-bearer"
    );
    assert_eq!(fields(grant)[3].1, CLIENT);
    let claims = claims_of(grant);
    assert_eq!(claims["iss"], CLIENT);
    assert_eq!(claims["sub"], CLIENT);
    assert_eq!(claims["aud"], TOKEN_ENDPOINT);
    assert_eq!(claims["exp"], SIGNED_AT + 60);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn every_grant_of_a_private_key_client_carries_an_assertion_of_its_own()
-> Result<(), TokenError> {
    let endpoint = Arc::new(
        FakeEndpoint::default().answering(vec![Ok(issued("at-1", 900)), Ok(issued("at-2", 900))]),
    );
    let clock = SetClock::at_the_epoch();
    clock.moves_by(Duration::from_secs(SIGNED_AT));
    let tokens = signing_tokens(&clock, &endpoint);

    tokens.token().await?;
    clock.moves_by(Duration::from_secs(600));
    tokens.token().await?;

    let grants = endpoint.grants();
    let [first, second] = grants.as_slice() else {
        panic!("two grants, not {}", grants.len());
    };
    assert_ne!(claims_of(first)["jti"], claims_of(second)["jti"]);
    assert_eq!(claims_of(first)["exp"], SIGNED_AT + 60);
    assert_eq!(claims_of(second)["exp"], SIGNED_AT + 660);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn the_jti_of_an_assertion_is_a_non_empty_text() -> Result<(), TokenError> {
    let endpoint = Arc::new(FakeEndpoint::default().issuing("at-1", 900));
    let clock = SetClock::at_the_epoch();

    signing_tokens(&clock, &endpoint).token().await?;

    let jti = claims_of(&endpoint.grants()[0])["jti"].clone();
    assert!(jti.as_str().is_some_and(|jti| !jti.is_empty()), "{jti}");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_private_key_client_that_was_told_no_token_endpoint_cannot_sign_for_one() {
    let endpoint = Arc::new(FakeEndpoint::default().issuing("at-1", 900));
    let clock = SetClock::at_the_epoch();
    let tokens = ClientTokens::new(
        private_key_credentials(),
        Arc::clone(&endpoint).source(),
        &clock.time(),
    );

    let refused = tokens
        .token()
        .await
        .expect_err("there is no audience to sign for");

    assert_eq!(refused, TokenError::NoAudience);
    assert_eq!(endpoint.grants(), Vec::<TokenForm>::new());
}
