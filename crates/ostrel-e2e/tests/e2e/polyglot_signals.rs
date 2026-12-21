//! A responder fixture of every language drains and exits with status 0 on `SIGTERM`.
//!
//! No cell of the matrix can reach it: a cell drops its responder, which kills it, and no cell sends the
//! signal. The responder says `ready` only once it listens for the signal, so the signal is sent after that
//! line and never after a delay; the process is then waited for until it exits or the bound is spent, and
//! its status is the thing asserted ([ADR 1041](../../../../docs/adr/1041-a-port-joins-the-matrix-with-two-executable-fixtures-that-speak-one-scripted-contract-on-their-command-line-and-standard-output.md)).

use ostrel_e2e::node_config::{CLIENT_ID, CLIENT_SECRET};
use ostrel_e2e::polyglot::fixtures::RustFixtures;
use ostrel_e2e::polyglot::language::Language;
use ostrel_e2e::polyglot::participants::responder_arguments;
use ostrel_e2e::polyglot::plan::{Matrix, Participants, Plan};
use ostrel_e2e::responder_process::ResponderProcess;
use ostrel_e2e::wait::GRACE;

use crate::support::{Test, cluster_serving_contracts};

/// The group the responder fixture serves in.
const GROUP: &str = "signals";

const RUST_CALLER: &str = env!("CARGO_BIN_EXE_ostrel-e2e-polyglot-caller");
const RUST_RESPONDER: &str = env!("CARGO_BIN_EXE_ostrel-e2e-polyglot-responder");

macro_rules! signals {
    ($($name:ident: $language:ident),+ $(,)?) => {
        /// Every language the tests below cover, in the order of the language table.
        const LANGUAGES: &[Language] = &[$(Language::$language),+];

        $(
            #[tokio::test(flavor = "multi_thread")]
            async fn $name() -> Test {
                Box::pin(cell(Language::$language)).await
            }
        )+
    };
}

signals! {
    the_rust_responder_drains_and_exits_zero_on_sigterm: Rust,
    the_java_responder_drains_and_exits_zero_on_sigterm: Java,
    the_typescript_responder_drains_and_exits_zero_on_sigterm: TypeScript,
    the_python_responder_drains_and_exits_zero_on_sigterm: Python,
}

/// A language added to the matrix without a test of its responder here fails instead of going unsignalled.
#[test]
fn every_language_of_the_matrix_has_its_responder_signalled() {
    assert_eq!(LANGUAGES, Language::ALL);
}

async fn cell(language: Language) -> Test {
    let matrix = Matrix::of_the_process(&RustFixtures {
        caller: RUST_CALLER.into(),
        responder: RUST_RESPONDER.into(),
    });
    match matrix.plan(language, language)? {
        Plan::Skipped(skip) => {
            say(&skip.to_string());
            Ok(())
        }
        Plan::NotYetPorted(gap) => {
            say(&gap.to_string());
            Ok(())
        }
        Plan::Run(participants) => Box::pin(ended_by_sigterm(&participants)).await,
    }
}

async fn ended_by_sigterm(participants: &Participants) -> Test {
    let cluster = cluster_serving_contracts(1).await?;
    let endpoint = cluster.node(0).data_endpoint();
    let mut responder = ResponderProcess::start_with(
        &participants.responder_fixture,
        &responder_arguments(&endpoint, CLIENT_ID, CLIENT_SECRET, GROUP),
    )?;
    responder.until_ready(GRACE).await?;

    responder.terminate()?;
    let status = responder.exited_within(GRACE).await?;

    assert_eq!(
        status.code(),
        Some(0),
        "the {} responder did not exit with status 0 on SIGTERM ({status}); it said {:?}",
        participants.responder,
        responder.events.lines()
    );
    Ok(())
}

#[expect(
    clippy::print_stderr,
    reason = "a language that does not run has nowhere else to say why"
)]
fn say(verdict: &str) {
    eprintln!("{verdict}");
}
