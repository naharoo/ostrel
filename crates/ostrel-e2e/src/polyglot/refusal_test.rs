use super::*;

use ostrel_sdk::{Interruption, RpcCode};

const REFUSED: &str = "the sdk of this request is older than this release of Ostrel serves";

/// A failure of a fixture's own, which carries no refusal of a node.
#[derive(Debug, thiserror::Error)]
#[error("the fixture cannot read its arguments")]
struct OfTheFixture;

/// A failure that carries another, as the failures of a fixture reach it.
#[derive(Debug, thiserror::Error)]
#[error("the call did not complete")]
struct Carrying(#[source] Box<dyn Error + Send + Sync + 'static>);

#[test]
fn the_message_of_a_refused_session_is_the_nodes_own() {
    let refused = ServeError::Refused {
        code: RpcCode::FailedPrecondition,
        message: REFUSED.to_owned(),
    };

    assert_eq!(node_refusal(&refused), Some(REFUSED.to_owned()));
}

#[test]
fn the_message_of_a_refused_call_is_the_nodes_own() {
    let refused = StreamBroken::Rpc {
        code: RpcCode::FailedPrecondition,
        message: REFUSED.to_owned(),
    };

    assert_eq!(node_refusal(&refused), Some(REFUSED.to_owned()));
}

#[test]
fn a_refusal_is_found_however_deep_the_failure_carries_it() {
    let carried = Carrying(Box::new(Interruption::BeforeAccepted {
        cause: StreamBroken::Rpc {
            code: RpcCode::FailedPrecondition,
            message: REFUSED.to_owned(),
        },
    }));

    assert_eq!(node_refusal(&carried), Some(REFUSED.to_owned()));
}

#[test]
fn a_failure_that_is_no_refusal_of_a_node_carries_no_message() {
    assert_eq!(node_refusal(&OfTheFixture), None);
}

#[test]
fn what_a_fixture_says_of_a_refusal_is_the_message_alone() {
    let carried = Carrying(Box::new(StreamBroken::Rpc {
        code: RpcCode::FailedPrecondition,
        message: REFUSED.to_owned(),
    }));

    assert_eq!(said_of(&carried), REFUSED);
}

/// A failure of the fixture's own is said in full, chain and all: nothing of it is hidden by the rule above.
#[test]
fn what_a_fixture_says_of_its_own_failure_is_the_whole_chain() {
    let carried = Carrying(Box::new(OfTheFixture));

    assert_eq!(
        said_of(&carried),
        "the call did not complete: the fixture cannot read its arguments"
    );
}

/// The rule the message of a refused call follows: the node's own words where it gave any, and the failure in
/// full where it gave none, so that nothing of a failure the node did not describe is hidden.
#[test]
fn the_message_of_a_call_the_node_described_is_the_nodes_own() {
    assert_eq!(said_by_the_node(REFUSED, &"the whole failure"), REFUSED);
}

#[test]
fn a_call_the_node_described_with_nothing_is_said_in_full() {
    assert_eq!(
        said_by_the_node("", &"the whole failure"),
        "the whole failure"
    );
}
