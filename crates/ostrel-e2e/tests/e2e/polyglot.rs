//! The cross-language matrix: each SDK as a caller against each SDK as a responder, over every Exchange
//! Pattern and over Broadcast, through three nodes on Redis.
//!
//! One test per pair of languages, generated from the product of the languages, so the matrix cannot be
//! partial; a pair that runs runs every exchange of [`Exchange::ALL`] and says so by what it returns. A pair
//! whose language has no fixtures yet is reported as a gap of the register and ends, and a machine that asked
//! for no matrix skips, as [ADR 1040](../../../../docs/adr/1040-the-cross-language-matrix-is-the-product-of-a-language-table-and-the-exchanges-and-every-cell-carries-a-verdict.md)
//! decides. What a fixture is, and what each exchange scripts, is [ADR 1041](../../../../docs/adr/1041-a-port-joins-the-matrix-with-two-executable-fixtures-that-speak-one-scripted-contract-on-their-command-line-and-standard-output.md).

use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::node_config::{CLIENT_ID, CLIENT_SECRET};
use ostrel_e2e::polyglot::exchange::Exchange;
use ostrel_e2e::polyglot::expectations::check;
use ostrel_e2e::polyglot::fixtures::RustFixtures;
use ostrel_e2e::polyglot::language::Language;
use ostrel_e2e::polyglot::participants::{caller_arguments, responder_arguments, transcript_of};
use ostrel_e2e::polyglot::plan::{Matrix, Participants, Plan};
use ostrel_e2e::responder_process::ResponderProcess;
use ostrel_e2e::wait::GRACE;

use crate::support::{Test, cluster_serving_contracts};

/// The nodes of the matrix: a caller on the first and a responder on each of the others, which is the shape of
/// the first acceptance criterion of M1.
const NODES: usize = 3;

/// The groups a pair serves in, one responder fixture each: two, so that a Broadcast has two branches.
const GROUPS: [&str; NODES - 1] = ["matrix-a", "matrix-b"];

const RUST_CALLER: &str = env!("CARGO_BIN_EXE_ostrel-e2e-polyglot-caller");
const RUST_RESPONDER: &str = env!("CARGO_BIN_EXE_ostrel-e2e-polyglot-responder");

macro_rules! matrix {
    ($($name:ident: $caller:ident calls $responder:ident),+ $(,)?) => {
        /// Every pair the tests below cover, in the order the product of the languages gives.
        const PAIRS: &[(Language, Language)] = &[$((Language::$caller, Language::$responder)),+];

        $(
            #[tokio::test(flavor = "multi_thread")]
            async fn $name() -> Test {
                Box::pin(pair(Language::$caller, Language::$responder)).await
            }
        )+
    };
}

matrix! {
    rust_calls_rust: Rust calls Rust,
    rust_calls_java: Rust calls Java,
    rust_calls_ts: Rust calls TypeScript,
    rust_calls_python: Rust calls Python,
    java_calls_rust: Java calls Rust,
    java_calls_java: Java calls Java,
    java_calls_ts: Java calls TypeScript,
    java_calls_python: Java calls Python,
    ts_calls_rust: TypeScript calls Rust,
    ts_calls_java: TypeScript calls Java,
    ts_calls_ts: TypeScript calls TypeScript,
    ts_calls_python: TypeScript calls Python,
    python_calls_rust: Python calls Rust,
    python_calls_java: Python calls Java,
    python_calls_ts: Python calls TypeScript,
    python_calls_python: Python calls Python,
}

/// The pairs the tests cover are the whole product of the languages: a language added to the matrix without a
/// test for each of its pairs fails here instead of shrinking the matrix.
#[test]
fn the_matrix_has_a_test_for_every_pair_of_languages() {
    let product: Vec<(Language, Language)> = Language::ALL
        .iter()
        .flat_map(|caller| {
            Language::ALL
                .iter()
                .map(move |responder| (*caller, *responder))
        })
        .collect();

    assert_eq!(PAIRS, product);
}

async fn pair(caller: Language, responder: Language) -> Test {
    let matrix = Matrix::of_the_process(&RustFixtures {
        caller: RUST_CALLER.into(),
        responder: RUST_RESPONDER.into(),
    });
    match matrix.plan(caller, responder)? {
        Plan::Skipped(skip) => {
            say(&skip.to_string());
            Ok(())
        }
        Plan::NotYetPorted(gap) => {
            say(&gap.to_string());
            Ok(())
        }
        Plan::Run(participants) => every_exchange(&participants).await,
    }
}

/// Runs every exchange of the matrix for one pair, and answers which ones ran.
async fn every_exchange(participants: &Participants) -> Test {
    let cluster = cluster_serving_contracts(NODES).await?;
    let responders = responders_of(&cluster, participants).await?;
    let groups: Vec<String> = GROUPS.iter().map(|group| (*group).to_owned()).collect();
    let endpoint = cluster.node(0).data_endpoint();

    let mut ran = Vec::new();
    for exchange in Exchange::ALL {
        let transcript = transcript_of(
            &participants.caller_fixture,
            &caller_arguments(&endpoint, CLIENT_ID, CLIENT_SECRET, exchange),
        )
        .await?;
        check(exchange, participants.responder, &groups, &transcript)?;
        ran.push(exchange);
    }

    assert_eq!(ran, Exchange::ALL.to_vec());
    drop(responders);
    Ok(())
}

/// One responder fixture per group, each on a node of its own and each registered before the first call.
async fn responders_of(
    cluster: &Cluster,
    participants: &Participants,
) -> Result<Vec<ResponderProcess>, Box<dyn std::error::Error>> {
    let mut started = Vec::new();
    for (index, group) in GROUPS.iter().enumerate() {
        let endpoint = cluster.node(index + 1).data_endpoint();
        started.push(ResponderProcess::start_with(
            &participants.responder_fixture,
            &responder_arguments(&endpoint, CLIENT_ID, CLIENT_SECRET, group),
        )?);
    }
    for responder in &started {
        responder.until_ready(GRACE).await?;
    }
    Ok(started)
}

#[expect(
    clippy::print_stderr,
    reason = "a pair that does not run has nowhere else to say why"
)]
fn say(verdict: &str) {
    eprintln!("{verdict}");
}
