use ostrel_proto::ostrel::gateway::v1::Outcome;

use super::*;

fn ts(micros: i64) -> Ts {
    Ts::try_from(micros).unwrap()
}

fn args(continuation: Continuation) -> Vec<String> {
    let rendered = format!("{:?}", continuation.push_args(ScriptArgs::new()));
    rendered
        .trim_matches(|c| c == '[' || c == ']')
        .split(", ")
        .map(|arg| arg.trim_matches('"').to_owned())
        .collect()
}

#[test]
fn every_next_maps_to_its_continuation() {
    let at = ts(500);
    assert_eq!(Continuation::of(&Next::Final), Ok(Continuation::Final));
    assert_eq!(
        Continuation::of(&Next::Stop {
            pending_outcome: Outcome::default()
        }),
        Ok(Continuation::Stop)
    );
    assert_eq!(
        Continuation::of(&Next::RetryAt(at)),
        Ok(Continuation::Retry(at))
    );
    assert_eq!(
        Continuation::of(&Next::Redeliver {
            span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
            queue_expires_at: at
        }),
        Ok(Continuation::Redeliver(at))
    );
    assert_eq!(
        Continuation::of(&Next::StopAndRetryAt(at)),
        Ok(Continuation::StopAndRetry(at))
    );
}

#[test]
fn a_continuation_is_sent_as_its_kind_and_time() {
    assert_eq!(args(Continuation::Final), ["final", ""]);
    assert_eq!(args(Continuation::Stop), ["stop", ""]);
    assert_eq!(args(Continuation::Retry(ts(7))), ["retry", "7"]);
    assert_eq!(args(Continuation::Redeliver(ts(8))), ["redeliver", "8"]);
    assert_eq!(args(Continuation::StopAndRetry(ts(9))), ["stop_retry", "9"]);
}
