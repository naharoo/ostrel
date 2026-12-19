//! The forwarded token of a streaming call is deleted when the stream's ending ends the call.

use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;

use super::{IDLE_TIMEOUT, stream_end, streaming_call, too_large, violated};
use crate::Backend;
use crate::conformance::forwarded_token::{assert_ended_without_it, assert_held, with_token};
use crate::conformance::samples::later;
use crate::conformance::scenarios::run;
use crate::conformance::{BackendFactory, ConformanceError, ConformanceFixture, conformance_start};
use crate::types::{AttemptResult, Next, ResolveReason, Transition};

pub async fn f352_a_forwarded_token_is_deleted_when_a_stream_resolution_ends_the_call<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for (how, reason) in [
        (
            "an interrupted stream",
            ResolveReason::StreamInterrupted { detail_code: None },
        ),
        ("an idle stream", ResolveReason::StreamIdle),
        (
            "a stream that broke its policy",
            ResolveReason::StreamViolated {
                outcome: too_large(),
            },
        ),
    ] {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let call = with_token(streaming_call(
            ExchangePattern::Channel,
            conformance_start(),
        ));
        let running = run(&fixture, call).await?;
        fixture
            .clock()
            .set(later(conformance_start(), IDLE_TIMEOUT))?;
        assert_held(backend, &running.call, how).await?;

        let ending = backend
            .resolve(stream_end(reason, running.call_id()))
            .await?;
        assert!(
            matches!(ending, Transition::Applied(_)),
            "{how} applies: {ending:?}"
        );
        assert_held(backend, &running.call, "while the attempt stops").await?;
        backend
            .complete(&running.attempt(), AttemptResult::Cancelled, Next::Final)
            .await?;

        assert_ended_without_it(backend, &running.call, how).await?;
    }

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = with_token(streaming_call(
        ExchangePattern::Channel,
        conformance_start(),
    ));
    backend.admit(call.clone()).await?;
    let ending = backend.resolve(violated(call.call_id, too_large())).await?;
    assert!(
        matches!(ending, Transition::Applied(_)),
        "a stream that broke its policy before any claim applies: {ending:?}"
    );
    assert_ended_without_it(backend, &call, "a violation of a call nobody claimed").await
}
