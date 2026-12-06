use std::time::Duration;

use ostrel_backend::types::Next;
use ostrel_proto::identifiers::{AttemptNumber, Ts};
use ostrel_proto::ostrel::RetryOn;
use ostrel_proto::ostrel::gateway::v1::{Outcome, OutcomeCode};

use ostrel_backend::Clock as _;

use super::*;
use crate::retry_decision::ATTEMPT_TIMEOUT;
use crate::test_support::{CallFixture, CallSettings, at_least_once, retrying};

const LONG_TIMEOUT: CallSettings = CallSettings {
    timeout: Duration::from_secs(120),
    stop_grace: None,
    result_retention: Duration::from_secs(3600),
};

fn failed(code: OutcomeCode) -> Outcome {
    Outcome {
        code: code.into(),
        ..Outcome::default()
    }
}

fn one_second_after(now: Ts) -> Ts {
    Ts::try_from(now.unix_micros() + 1_000_000).expect("the test instant is valid")
}

#[tokio::test]
async fn a_failure_the_policy_retries_is_retried_after_the_first_backoff() {
    let fixture = CallFixture::running_with(LONG_TIMEOUT, |policy| {
        at_least_once(0)(policy);
        retrying(3, &[RetryOn::ResponderFailed])(policy);
    })
    .await;
    let record = fixture.record().await;
    let now = fixture.clock.now();

    let next = next_after(
        &record,
        AttemptNumber::FIRST,
        &failed(OutcomeCode::ResponderFailed),
        now,
    );

    assert_eq!(next, Next::RetryAt(one_second_after(now)));
}

#[tokio::test]
async fn a_failure_the_policy_does_not_list_is_final() {
    let fixture =
        CallFixture::running_with(LONG_TIMEOUT, retrying(3, &[RetryOn::NoResponders])).await;
    let record = fixture.record().await;

    let next = next_after(
        &record,
        AttemptNumber::FIRST,
        &failed(OutcomeCode::ResponderFailed),
        fixture.clock.now(),
    );

    assert_eq!(next, Next::Final);
}

#[tokio::test]
async fn a_policy_that_allows_one_attempt_never_retries() {
    let fixture =
        CallFixture::running_with(LONG_TIMEOUT, retrying(1, &[RetryOn::ResponderFailed])).await;
    let record = fixture.record().await;

    let next = next_after(
        &record,
        AttemptNumber::FIRST,
        &failed(OutcomeCode::ResponderFailed),
        fixture.clock.now(),
    );

    assert_eq!(next, Next::Final);
}

#[tokio::test]
async fn a_call_with_no_retry_policy_is_final() {
    let fixture = CallFixture::running(LONG_TIMEOUT).await;
    let record = fixture.record().await;

    let next = next_after(
        &record,
        AttemptNumber::FIRST,
        &failed(OutcomeCode::ResponderFailed),
        fixture.clock.now(),
    );

    assert_eq!(next, Next::Final);
}

#[tokio::test]
async fn an_attempt_that_may_have_run_is_not_retried_for_an_at_most_once_call() {
    let fixture =
        CallFixture::running_with(LONG_TIMEOUT, retrying(3, &[RetryOn::ResponderLost])).await;
    let record = fixture.record().await;

    let next = next_after(
        &record,
        AttemptNumber::FIRST,
        &failed(OutcomeCode::ResponderLost),
        fixture.clock.now(),
    );

    assert_eq!(next, Next::Final);
}

#[tokio::test]
async fn an_attempt_that_may_have_run_is_retried_for_an_at_least_once_call() {
    let fixture = CallFixture::running_with(LONG_TIMEOUT, |policy| {
        at_least_once(0)(policy);
        retrying(3, &[RetryOn::ResponderLost])(policy);
    })
    .await;
    let record = fixture.record().await;
    let now = fixture.clock.now();

    let next = next_after(
        &record,
        AttemptNumber::FIRST,
        &failed(OutcomeCode::ResponderLost),
        now,
    );

    assert_eq!(next, Next::RetryAt(one_second_after(now)));
}

#[tokio::test]
async fn an_attempt_that_is_no_longer_the_current_one_is_never_retried() {
    let fixture =
        CallFixture::running_with(LONG_TIMEOUT, retrying(3, &[RetryOn::ResponderFailed])).await;
    let mut record = fixture.record().await;
    record.branches[0].current_attempt = AttemptNumber::try_from(2).expect("attempt 2 is a number");

    let next = next_after(
        &record,
        AttemptNumber::FIRST,
        &failed(OutcomeCode::ResponderFailed),
        fixture.clock.now(),
    );

    assert_eq!(next, Next::Final);
}

#[tokio::test]
async fn a_call_that_already_has_a_pending_outcome_is_not_retried() {
    let fixture =
        CallFixture::running_with(LONG_TIMEOUT, retrying(3, &[RetryOn::ResponderFailed])).await;
    let mut record = fixture.record().await;
    record.branches[0].pending_outcome = Some(failed(OutcomeCode::Cancelled));

    let next = next_after(
        &record,
        AttemptNumber::FIRST,
        &failed(OutcomeCode::ResponderFailed),
        fixture.clock.now(),
    );

    assert_eq!(next, Next::Final);
}

#[tokio::test]
async fn a_retry_that_could_not_finish_before_the_deadline_is_not_made() {
    let fixture = CallFixture::running_with(
        CallSettings {
            timeout: Duration::from_secs(1),
            ..LONG_TIMEOUT
        },
        retrying(3, &[RetryOn::ResponderFailed]),
    )
    .await;
    let record = fixture.record().await;

    let next = next_after(
        &record,
        AttemptNumber::FIRST,
        &failed(OutcomeCode::ResponderFailed),
        fixture.clock.now(),
    );

    assert_eq!(next, Next::Final);
}

#[tokio::test]
async fn the_retries_already_scheduled_are_the_budget_and_the_backoff_grows_with_them() {
    let fixture = CallFixture::running_with(LONG_TIMEOUT, |policy| {
        at_least_once(0)(policy);
        retrying(3, &[RetryOn::ResponderFailed])(policy);
    })
    .await;
    let mut record = fixture.record().await;
    let now = fixture.clock.now();
    record.branches[0].retries = 1;

    let second = next_after(
        &record,
        AttemptNumber::FIRST,
        &failed(OutcomeCode::ResponderFailed),
        now,
    );
    record.branches[0].retries = 2;
    let third = next_after(
        &record,
        AttemptNumber::FIRST,
        &failed(OutcomeCode::ResponderFailed),
        now,
    );

    assert_eq!(
        second,
        Next::RetryAt(
            Ts::try_from(now.unix_micros() + 2_000_000).expect("the test instant is valid")
        )
    );
    assert_eq!(third, Next::Final, "three attempts are two retries");
}

fn attempt_timeout() -> Outcome {
    Outcome {
        code: OutcomeCode::DeadlineExceeded.into(),
        detail_code: ATTEMPT_TIMEOUT.to_owned(),
        ..Outcome::default()
    }
}

fn stops_with(pending_outcome: Outcome) -> Next {
    Next::Stop { pending_outcome }
}

fn retries_attempt_timeouts(policy: &mut ostrel_proto::ostrel::internal::v1::PolicySnapshot) {
    at_least_once(0)(policy);
    retrying(3, &[RetryOn::AttemptTimeout])(policy);
}

#[tokio::test]
async fn an_attempt_timeout_the_policy_retries_stops_the_attempt_and_schedules_the_next_one() {
    let fixture = CallFixture::running_with(LONG_TIMEOUT, retries_attempt_timeouts).await;
    let record = fixture.record().await;
    let now = fixture.clock.now();

    let next = next_after(&record, AttemptNumber::FIRST, &attempt_timeout(), now);

    assert_eq!(next, Next::StopAndRetryAt(one_second_after(now)));
}

#[tokio::test]
async fn an_attempt_timeout_of_an_at_most_once_call_stops_the_attempt_and_is_never_retried() {
    let fixture =
        CallFixture::running_with(LONG_TIMEOUT, retrying(3, &[RetryOn::AttemptTimeout])).await;
    let record = fixture.record().await;

    let next = next_after(
        &record,
        AttemptNumber::FIRST,
        &attempt_timeout(),
        fixture.clock.now(),
    );

    assert_eq!(next, stops_with(attempt_timeout()));
}

#[tokio::test]
async fn an_attempt_timeout_the_policy_does_not_list_stops_the_attempt_with_the_timeout_pending() {
    let fixture = CallFixture::running_with(LONG_TIMEOUT, |policy| {
        at_least_once(0)(policy);
        retrying(3, &[RetryOn::ResponderFailed])(policy);
    })
    .await;
    let record = fixture.record().await;

    let next = next_after(
        &record,
        AttemptNumber::FIRST,
        &attempt_timeout(),
        fixture.clock.now(),
    );

    assert_eq!(next, stops_with(attempt_timeout()));
}

#[tokio::test]
async fn an_attempt_timeout_of_a_call_with_no_retry_policy_stops_the_attempt_with_the_timeout_pending()
 {
    let fixture = CallFixture::running_with(LONG_TIMEOUT, at_least_once(0)).await;
    let record = fixture.record().await;

    let next = next_after(
        &record,
        AttemptNumber::FIRST,
        &attempt_timeout(),
        fixture.clock.now(),
    );

    assert_eq!(next, stops_with(attempt_timeout()));
}

#[tokio::test]
async fn an_attempt_timeout_after_the_last_attempt_stops_the_attempt_with_the_timeout_pending() {
    let fixture = CallFixture::running_with(LONG_TIMEOUT, retries_attempt_timeouts).await;
    let mut record = fixture.record().await;
    record.branches[0].retries = 2;

    let next = next_after(
        &record,
        AttemptNumber::FIRST,
        &attempt_timeout(),
        fixture.clock.now(),
    );

    assert_eq!(next, stops_with(attempt_timeout()));
}

#[tokio::test]
async fn an_attempt_timeout_whose_retry_could_not_finish_before_the_deadline_is_not_retried() {
    let fixture = CallFixture::running_with(
        CallSettings {
            timeout: Duration::from_secs(1),
            ..LONG_TIMEOUT
        },
        retries_attempt_timeouts,
    )
    .await;
    let record = fixture.record().await;

    let next = next_after(
        &record,
        AttemptNumber::FIRST,
        &attempt_timeout(),
        fixture.clock.now(),
    );

    assert_eq!(next, stops_with(attempt_timeout()));
}

#[tokio::test]
async fn an_attempt_timeout_of_an_attempt_that_is_no_longer_the_current_one_is_never_retried() {
    let fixture = CallFixture::running_with(LONG_TIMEOUT, retries_attempt_timeouts).await;
    let mut record = fixture.record().await;
    record.branches[0].current_attempt = AttemptNumber::try_from(2).expect("attempt 2 is a number");

    let next = next_after(
        &record,
        AttemptNumber::FIRST,
        &attempt_timeout(),
        fixture.clock.now(),
    );

    assert_eq!(next, stops_with(attempt_timeout()));
}

#[tokio::test]
async fn an_attempt_timeout_of_a_call_that_has_a_pending_outcome_or_a_cancel_is_never_retried() {
    let fixture = CallFixture::running_with(LONG_TIMEOUT, retries_attempt_timeouts).await;
    let mut pending = fixture.record().await;
    pending.branches[0].pending_outcome = Some(failed(OutcomeCode::Cancelled));
    let mut cancelled = fixture.record().await;
    cancelled.cancel = Some(ostrel_backend::types::CancelMark {
        requested_at: fixture.clock.now(),
        reason: "caller gave up".to_owned(),
        by: "client-a".to_owned(),
    });

    for record in [pending, cancelled] {
        let next = next_after(
            &record,
            AttemptNumber::FIRST,
            &attempt_timeout(),
            fixture.clock.now(),
        );

        assert_eq!(next, stops_with(attempt_timeout()));
    }
}

#[tokio::test]
async fn a_deadline_exceeded_that_is_not_an_attempt_timeout_is_not_retried_as_one() {
    let fixture = CallFixture::running_with(LONG_TIMEOUT, retries_attempt_timeouts).await;
    let record = fixture.record().await;

    let next = next_after(
        &record,
        AttemptNumber::FIRST,
        &failed(OutcomeCode::DeadlineExceeded),
        fixture.clock.now(),
    );

    assert_eq!(next, Next::Final);
}
