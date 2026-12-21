//! The support window across versions: a node serving a release the test chose, judging the version every SDK
//! of the matrix announces.
//!
//! The release is the free variable and the stamp never moves, which is how every verdict of the window is
//! reached without any SDK gaining a way to announce a version it was not built at
//! ([ADR 1043](../../../../docs/adr/1043-the-support-window-is-proven-by-moving-the-release-a-node-serves-and-a-participant-s-stamp-is-the-version-its-build-announces.md)).
//! One test per language and case, generated from the product, so the window cannot be partial; a language
//! whose fixtures have not landed is reported as a gap of the register, as the matrix reports it.

use std::error::Error;
use std::sync::Arc;

use ostrel::dev::settings::DevSettings;
use ostrel::node::embedding::Embedding;
use ostrel_backend::SystemClock;
use ostrel_contract_fixtures::example_contract;
use ostrel_core::sdk_support::{SdkSupport, SdkVersion};
use ostrel_e2e::polyglot::exchange::Exchange;
use ostrel_e2e::polyglot::expectations::{check, check_against, refused};
use ostrel_e2e::polyglot::fixtures::RustFixtures;
use ostrel_e2e::polyglot::language::Language;
use ostrel_e2e::polyglot::participants::{attempt_of, caller_arguments, responder_arguments};
use ostrel_e2e::polyglot::plan::{Matrix, Participants, Plan};
use ostrel_e2e::polyglot::window::{Stamp, WindowCase, refusal};
use ostrel_e2e::raw_client::{RawClient, hello};
use ostrel_e2e::responder_process::{ReadyError, ResponderProcess};
use ostrel_e2e::wait::GRACE;
use ostrel_gateway_proto::ostrel::gateway::v1::SdkStatus;
use ostrel_gateway_proto::ostrel::gateway::v1::session_server_frame::Frame;
use ostrel_testkit::node::{LISTENER, Node};
use tonic::Code;

use crate::support::Test;

/// The group the responder fixture of a window cell serves in: one is enough, because what a case varies is
/// the release and not the shape of the exchange.
const GROUP: &str = "window";

/// The exchange every cell of the window performs: the shortest one, since the window is asked of every rpc.
const EXCHANGE: Exchange = Exchange::RequestResponse;

/// The client of a window cell. A dev node admits any client without reading a credential.
const CLIENT_ID: &str = "matrix";
const SECRET: &str = "unused";

const RUST_CALLER: &str = env!("CARGO_BIN_EXE_ostrel-e2e-polyglot-caller");
const RUST_RESPONDER: &str = env!("CARGO_BIN_EXE_ostrel-e2e-polyglot-responder");

macro_rules! window {
    ($($name:ident: $language:ident $case:ident),+ $(,)?) => {
        /// Every cell the tests below cover, in the order the product of the languages and the cases gives.
        const CELLS: &[(Language, WindowCase)] =
            &[$((Language::$language, WindowCase::$case)),+];

        $(
            #[tokio::test(flavor = "multi_thread")]
            async fn $name() -> Test {
                Box::pin(cell(Language::$language, WindowCase::$case)).await
            }
        )+
    };
}

window! {
    rust_inside_the_window: Rust Inside,
    rust_deprecated: Rust Deprecated,
    rust_below_the_window: Rust BelowTheWindow,
    rust_of_an_earlier_line: Rust OfAnEarlierLine,
    java_inside_the_window: Java Inside,
    java_deprecated: Java Deprecated,
    java_below_the_window: Java BelowTheWindow,
    java_of_an_earlier_line: Java OfAnEarlierLine,
    ts_inside_the_window: TypeScript Inside,
    ts_deprecated: TypeScript Deprecated,
    ts_below_the_window: TypeScript BelowTheWindow,
    ts_of_an_earlier_line: TypeScript OfAnEarlierLine,
    python_inside_the_window: Python Inside,
    python_deprecated: Python Deprecated,
    python_below_the_window: Python BelowTheWindow,
    python_of_an_earlier_line: Python OfAnEarlierLine,
}

/// The cells the tests cover are the whole product of the languages and the cases: a language or a case added
/// without a test for each of its cells fails here instead of shrinking the window.
#[test]
fn the_window_has_a_test_for_every_language_in_every_case() {
    let product: Vec<(Language, WindowCase)> = Language::ALL
        .iter()
        .flat_map(|language| WindowCase::ALL.iter().map(|case| (*language, *case)))
        .collect();

    assert_eq!(CELLS, product);
}

macro_rules! at_the_wire {
    ($($name:ident: $case:ident),+ $(,)?) => {
        /// Every case read at the wire, in the order of the table of the cases.
        const READ_AT_THE_WIRE: &[WindowCase] = &[$(WindowCase::$case),+];

        $(
            #[tokio::test(flavor = "multi_thread")]
            async fn $name() -> Test {
                Box::pin(judged_at_the_wire(WindowCase::$case)).await
            }
        )+
    };
}

at_the_wire! {
    a_session_inside_the_window_is_welcomed_as_supported: Inside,
    a_session_below_the_window_of_a_release_is_welcomed_as_deprecated: Deprecated,
    a_session_below_what_a_release_serves_is_refused: BelowTheWindow,
    a_session_of_an_earlier_line_is_refused: OfAnEarlierLine,
}

#[test]
fn every_case_of_the_window_is_read_at_the_wire() {
    assert_eq!(READ_AT_THE_WIRE, WindowCase::ALL);
}

/// What the node tells a Session that announces the stamp, read from the `Welcome` itself. It needs no fixture
/// of any language, because the window reads the version of an SDK and not its name.
async fn judged_at_the_wire(case: WindowCase) -> Test {
    let node = node_serving(case).await?;
    let endpoint = endpoint_of(&node)?;
    let raw = RawClient::without_credentials(&endpoint)?;
    let mut session = raw.session();

    if case.serves() {
        session.send(hello()).await?;
        let welcomed = session
            .next(GRACE)
            .await?
            .ok_or("the node ended the session without welcoming it")?;
        let Some(Frame::Welcome(welcome)) = welcomed.frame else {
            return Err(format!("the node answered the hello with {welcomed:?}").into());
        };
        assert_eq!(welcome.sdk_status(), expected_status(case), "{case}");
    } else {
        let status = session.refusal_after_sending(hello(), GRACE).await?;

        assert_eq!(status.code(), Code::FailedPrecondition, "{case}");
        assert_eq!(status.message(), refusal(), "{case}");
    }
    node.shutdown().await?;
    Ok(())
}

/// What the `Welcome` of a Session says about the stamp under the release of `case`.
fn expected_status(case: WindowCase) -> SdkStatus {
    match case.support() {
        SdkSupport::Supported => SdkStatus::Supported,
        SdkSupport::Deprecated => SdkStatus::Deprecated,
        SdkSupport::Unsupported | SdkSupport::Unknown => SdkStatus::Unspecified,
    }
}

async fn cell(language: Language, case: WindowCase) -> Test {
    let matrix = Matrix::of_the_process(&RustFixtures {
        caller: RUST_CALLER.into(),
        responder: RUST_RESPONDER.into(),
    });
    match matrix.plan(language, language)? {
        Plan::Skipped(skip) => {
            say(&format!("{case}: {skip}"));
            Ok(())
        }
        Plan::NotYetPorted(gap) => {
            say(&format!("{case}: {gap}"));
            Ok(())
        }
        Plan::Run(participants) => Box::pin(under_the_release_of(&participants, case)).await,
    }
}

/// One cell of the window: the fixtures of a language against a node serving the release of `case`, which
/// either serves them or refuses both of them with the message the matrix expects.
async fn under_the_release_of(participants: &Participants, case: WindowCase) -> Test {
    let node = node_serving(case).await?;
    let endpoint = endpoint_of(&node)?;
    let mut responder = ResponderProcess::start_with(
        &participants.responder_fixture,
        &responder_arguments(&endpoint, CLIENT_ID, SECRET, GROUP),
    )?;
    let serving = responder.until_ready(GRACE).await;
    let (attempt, complained) = attempt_of(
        &participants.caller_fixture,
        &caller_arguments(&endpoint, CLIENT_ID, SECRET, EXCHANGE),
    )
    .await?;

    if case.serves() {
        serving?;
        let announced = announced_to_the_node(&node).await?;
        assert_eq!(
            announced,
            vec![format!(
                "{}/{}",
                participants.responder.sdk_name(),
                Stamp::of_the_build()?
            )],
            "the responder announced an sdk the case was not derived from"
        );
        assert!(
            attempt.answered,
            "{case}: the caller was not answered; it said {:?} and {complained:?}",
            attempt.transcript.lines()
        );
        check(
            EXCHANGE,
            participants.responder,
            &[GROUP.to_owned()],
            &attempt.transcript,
        )?;
    } else {
        let Err(ReadyError::Refused { reason, .. }) = serving else {
            return Err(format!("{case}: the responder was not refused: {serving:?}").into());
        };
        assert_eq!(reason, refusal(), "{case}");
        let status = responder.exited_within(GRACE).await?;
        assert_eq!(
            status.code(),
            Some(1),
            "{case}: a responder that is refused ends with status 1, and this one ended with {status}"
        );
        assert!(
            !attempt.answered,
            "{case}: the caller was answered under a release that refuses its sdk: {:?}",
            attempt.transcript.lines()
        );
        check_against(EXCHANGE, refused(&refusal()), &attempt.transcript)?;
    }
    drop(responder);
    node.shutdown().await?;
    Ok(())
}

/// What the node itself saw the SDKs of its registrations announce, which is the stamp the cases are derived
/// from: a participant that announced another version is seen here and not only by an outcome.
async fn announced_to_the_node(node: &Node) -> Result<Vec<String>, Box<dyn Error>> {
    let control = node
        .ports()
        .control
        .ok_or("the node serves no control port")?;
    let listed: serde_json::Value = reqwest::Client::new()
        .get(format!("http://{control}/api/v1/registrations"))
        .bearer_auth("any-token-at-all")
        .send()
        .await?
        .json()
        .await?;
    let items = listed
        .get("items")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| format!("the registrations of the node are not a list: {listed}"))?;
    Ok(items
        .iter()
        .map(|registration| {
            registration
                .get("sdk")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("none")
                .to_owned()
        })
        .collect())
}

/// A node of its own, serving the release of `case` and the example contract, on ports the system picked.
async fn node_serving(case: WindowCase) -> Result<Node, Box<dyn Error>> {
    let node = node_of(case.release_served(Stamp::of_the_build()?)).await?;
    node.push(example_contract::PACKAGE, example_contract::DESCRIPTOR_SET)
        .await?;
    Ok(node)
}

async fn node_of(release: SdkVersion) -> Result<Node, Box<dyn Error>> {
    let (embedding, bound) = Embedding::on(Arc::new(SystemClock));
    Ok(Node::start_embedded(
        DevSettings::built_in().on_free_ports(),
        embedding.serving_release(release),
        bound,
    )
    .await?)
}

fn endpoint_of(node: &Node) -> Result<String, Box<dyn Error>> {
    let address = node
        .ports()
        .listener(LISTENER)
        .ok_or("the node serves no listener the fixtures can call through")?;
    Ok(format!("http://{address}"))
}

#[expect(
    clippy::print_stderr,
    reason = "a cell that does not run has nowhere else to say why"
)]
fn say(verdict: &str) {
    eprintln!("{verdict}");
}
