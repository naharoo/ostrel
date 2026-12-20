use std::time::Duration;

use ostrel_backend::types::{BranchRecord, CallRecord, Next};
use ostrel_gateway_proto::identifiers::{AttemptNumber, Branch};
use ostrel_gateway_proto::ostrel::gateway::v1::{Outcome, OutcomeCode};
use ostrel_gateway_proto::ostrel::{Delivery, RetryOn};
use ostrel_values::Ts;

use ostrel_backend::Clock as _;

use super::*;
use crate::retry_decision::{ATTEMPT_TIMEOUT, PROGRESS_TIMEOUT};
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

fn retries_failures(policy: &mut ostrel_proto::ostrel::internal::v1::PolicySnapshot) {
    at_least_once(0)(policy);
    retrying(3, &[RetryOn::ResponderFailed])(policy);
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
        &Branch::Unicast,
        AttemptNumber::FIRST,
        &failed(OutcomeCode::ResponderFailed),
        now,
        &BackoffDraw::UNIFORM,
    );

    assert_eq!(next, Next::RetryAt(one_second_after(now)));
}

#[tokio::test]
async fn a_failure_the_policy_does_not_list_is_final() {
    let fixture = CallFixture::running_with(LONG_TIMEOUT, |policy| {
        at_least_once(0)(policy);
        retrying(3, &[RetryOn::NoResponders])(policy);
    })
    .await;
    let record = fixture.record().await;
    let now = fixture.clock.now();

    let listed = next_after(
        &record,
        &Branch::Unicast,
        AttemptNumber::FIRST,
        &failed(OutcomeCode::NoResponders),
        now,
        &BackoffDraw::UNIFORM,
    );
    let not_listed = next_after(
        &record,
        &Branch::Unicast,
        AttemptNumber::FIRST,
        &failed(OutcomeCode::ResponderFailed),
        now,
        &BackoffDraw::UNIFORM,
    );

    assert_eq!(listed, Next::RetryAt(one_second_after(now)));
    assert_eq!(not_listed, Next::Final);
}

#[tokio::test]
async fn a_policy_that_allows_one_attempt_never_retries() {
    let fixture = CallFixture::running_with(LONG_TIMEOUT, |policy| {
        at_least_once(0)(policy);
        retrying(1, &[RetryOn::ResponderFailed])(policy);
    })
    .await;
    let record = fixture.record().await;
    let two_attempts = CallFixture::running_with(LONG_TIMEOUT, |policy| {
        at_least_once(0)(policy);
        retrying(2, &[RetryOn::ResponderFailed])(policy);
    })
    .await;
    let now = fixture.clock.now();

    let one = next_after(
        &record,
        &Branch::Unicast,
        AttemptNumber::FIRST,
        &failed(OutcomeCode::ResponderFailed),
        now,
        &BackoffDraw::UNIFORM,
    );
    let two = next_after(
        &two_attempts.record().await,
        &Branch::Unicast,
        AttemptNumber::FIRST,
        &failed(OutcomeCode::ResponderFailed),
        now,
        &BackoffDraw::UNIFORM,
    );

    assert_eq!(one, Next::Final);
    assert_eq!(two, Next::RetryAt(one_second_after(now)));
}

#[tokio::test]
async fn a_call_with_no_retry_policy_is_final() {
    let fixture = CallFixture::running_with(LONG_TIMEOUT, at_least_once(0)).await;
    let record = fixture.record().await;

    let next = next_after(
        &record,
        &Branch::Unicast,
        AttemptNumber::FIRST,
        &failed(OutcomeCode::ResponderFailed),
        fixture.clock.now(),
        &BackoffDraw::UNIFORM,
    );

    assert_eq!(next, Next::Final);
}

#[tokio::test]
async fn an_attempt_that_may_have_run_is_not_retried_for_an_at_most_once_call() {
    let fixture = CallFixture::running_with(LONG_TIMEOUT, |policy| {
        policy.delivery = Delivery::AtMostOnce.into();
        retrying(3, &[RetryOn::ResponderLost])(policy);
    })
    .await;
    let record = fixture.record().await;

    let next = next_after(
        &record,
        &Branch::Unicast,
        AttemptNumber::FIRST,
        &failed(OutcomeCode::ResponderLost),
        fixture.clock.now(),
        &BackoffDraw::UNIFORM,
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
        &Branch::Unicast,
        AttemptNumber::FIRST,
        &failed(OutcomeCode::ResponderLost),
        now,
        &BackoffDraw::UNIFORM,
    );

    assert_eq!(next, Next::RetryAt(one_second_after(now)));
}

#[tokio::test]
async fn an_attempt_that_is_no_longer_the_current_one_is_never_retried() {
    let fixture = CallFixture::running_with(LONG_TIMEOUT, retries_failures).await;
    let current = fixture.record().await;
    let mut moved_on = fixture.record().await;
    moved_on.branches[0].current_attempt =
        AttemptNumber::try_from(2).expect("attempt 2 is a number");
    let now = fixture.clock.now();

    let of_current = next_after(
        &current,
        &Branch::Unicast,
        AttemptNumber::FIRST,
        &failed(OutcomeCode::ResponderFailed),
        now,
        &BackoffDraw::UNIFORM,
    );
    let of_stale = next_after(
        &moved_on,
        &Branch::Unicast,
        AttemptNumber::FIRST,
        &failed(OutcomeCode::ResponderFailed),
        now,
        &BackoffDraw::UNIFORM,
    );

    assert_eq!(of_current, Next::RetryAt(one_second_after(now)));
    assert_eq!(of_stale, Next::Final);
}

#[tokio::test]
async fn a_call_that_already_has_a_pending_outcome_is_not_retried() {
    let fixture = CallFixture::running_with(LONG_TIMEOUT, retries_failures).await;
    let without = fixture.record().await;
    let mut with_pending = fixture.record().await;
    with_pending.branches[0].pending_outcome = Some(failed(OutcomeCode::Cancelled));
    let now = fixture.clock.now();

    let free = next_after(
        &without,
        &Branch::Unicast,
        AttemptNumber::FIRST,
        &failed(OutcomeCode::ResponderFailed),
        now,
        &BackoffDraw::UNIFORM,
    );
    let pending = next_after(
        &with_pending,
        &Branch::Unicast,
        AttemptNumber::FIRST,
        &failed(OutcomeCode::ResponderFailed),
        now,
        &BackoffDraw::UNIFORM,
    );

    assert_eq!(free, Next::RetryAt(one_second_after(now)));
    assert_eq!(pending, Next::Final);
}

#[tokio::test]
async fn a_call_with_a_cancel_is_not_retried() {
    let fixture = CallFixture::running_with(LONG_TIMEOUT, retries_failures).await;
    let mut cancelled = fixture.record().await;
    cancelled.cancel = Some(ostrel_backend::types::CancelMark {
        requested_at: fixture.clock.now(),
        reason: "caller gave up".to_owned(),
        by: "client-a".to_owned(),
    });

    let next = next_after(
        &cancelled,
        &Branch::Unicast,
        AttemptNumber::FIRST,
        &failed(OutcomeCode::ResponderFailed),
        fixture.clock.now(),
        &BackoffDraw::UNIFORM,
    );

    assert_eq!(next, Next::Final);
}

#[tokio::test]
async fn a_retry_that_could_not_finish_before_the_deadline_is_not_made() {
    let short = CallFixture::running_with(
        CallSettings {
            timeout: Duration::from_secs(1),
            ..LONG_TIMEOUT
        },
        retries_failures,
    )
    .await;
    let long = CallFixture::running_with(LONG_TIMEOUT, retries_failures).await;

    let too_late = next_after(
        &short.record().await,
        &Branch::Unicast,
        AttemptNumber::FIRST,
        &failed(OutcomeCode::ResponderFailed),
        short.clock.now(),
        &BackoffDraw::UNIFORM,
    );
    let in_time = next_after(
        &long.record().await,
        &Branch::Unicast,
        AttemptNumber::FIRST,
        &failed(OutcomeCode::ResponderFailed),
        long.clock.now(),
        &BackoffDraw::UNIFORM,
    );

    assert_eq!(too_late, Next::Final);
    assert_eq!(in_time, Next::RetryAt(one_second_after(long.clock.now())));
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
        &Branch::Unicast,
        AttemptNumber::FIRST,
        &failed(OutcomeCode::ResponderFailed),
        now,
        &BackoffDraw::UNIFORM,
    );
    record.branches[0].retries = 2;
    let third = next_after(
        &record,
        &Branch::Unicast,
        AttemptNumber::FIRST,
        &failed(OutcomeCode::ResponderFailed),
        now,
        &BackoffDraw::UNIFORM,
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

    let next = next_after(
        &record,
        &Branch::Unicast,
        AttemptNumber::FIRST,
        &attempt_timeout(),
        now,
        &BackoffDraw::UNIFORM,
    );

    assert_eq!(next, Next::StopAndRetryAt(one_second_after(now)));
}

#[tokio::test]
async fn an_attempt_timeout_of_an_at_most_once_call_stops_the_attempt_and_is_never_retried() {
    let fixture =
        CallFixture::running_with(LONG_TIMEOUT, retrying(3, &[RetryOn::AttemptTimeout])).await;
    let record = fixture.record().await;

    let next = next_after(
        &record,
        &Branch::Unicast,
        AttemptNumber::FIRST,
        &attempt_timeout(),
        fixture.clock.now(),
        &BackoffDraw::UNIFORM,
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
        &Branch::Unicast,
        AttemptNumber::FIRST,
        &attempt_timeout(),
        fixture.clock.now(),
        &BackoffDraw::UNIFORM,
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
        &Branch::Unicast,
        AttemptNumber::FIRST,
        &attempt_timeout(),
        fixture.clock.now(),
        &BackoffDraw::UNIFORM,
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
        &Branch::Unicast,
        AttemptNumber::FIRST,
        &attempt_timeout(),
        fixture.clock.now(),
        &BackoffDraw::UNIFORM,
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
    let roomy = CallFixture::running_with(LONG_TIMEOUT, retries_attempt_timeouts).await;

    let next = next_after(
        &record,
        &Branch::Unicast,
        AttemptNumber::FIRST,
        &attempt_timeout(),
        fixture.clock.now(),
        &BackoffDraw::UNIFORM,
    );
    let with_room = next_after(
        &roomy.record().await,
        &Branch::Unicast,
        AttemptNumber::FIRST,
        &attempt_timeout(),
        roomy.clock.now(),
        &BackoffDraw::UNIFORM,
    );

    assert_eq!(next, stops_with(attempt_timeout()));
    assert_eq!(
        with_room,
        Next::StopAndRetryAt(one_second_after(roomy.clock.now()))
    );
}

#[tokio::test]
async fn the_attempt_timeout_of_the_policy_is_the_time_a_retry_must_leave_before_the_deadline() {
    let leaves_a_tenth = CallFixture::running_with(LONG_TIMEOUT, retries_failures).await;
    let leaves_the_whole_timeout = CallFixture::running_with(LONG_TIMEOUT, |policy| {
        retries_failures(policy);
        policy.attempt_timeout_ms = Some(120_000);
    })
    .await;

    let tenth = next_after(
        &leaves_a_tenth.record().await,
        &Branch::Unicast,
        AttemptNumber::FIRST,
        &failed(OutcomeCode::ResponderFailed),
        leaves_a_tenth.clock.now(),
        &BackoffDraw::UNIFORM,
    );
    let whole = next_after(
        &leaves_the_whole_timeout.record().await,
        &Branch::Unicast,
        AttemptNumber::FIRST,
        &failed(OutcomeCode::ResponderFailed),
        leaves_the_whole_timeout.clock.now(),
        &BackoffDraw::UNIFORM,
    );

    assert_eq!(
        tenth,
        Next::RetryAt(one_second_after(leaves_a_tenth.clock.now()))
    );
    assert_eq!(whole, Next::Final);
}

#[tokio::test]
async fn an_attempt_timeout_of_an_attempt_that_is_no_longer_the_current_one_is_never_retried() {
    let fixture = CallFixture::running_with(LONG_TIMEOUT, retries_attempt_timeouts).await;
    let current = fixture.record().await;
    let mut record = fixture.record().await;
    record.branches[0].current_attempt = AttemptNumber::try_from(2).expect("attempt 2 is a number");
    let now = fixture.clock.now();

    let of_current = next_after(
        &current,
        &Branch::Unicast,
        AttemptNumber::FIRST,
        &attempt_timeout(),
        now,
        &BackoffDraw::UNIFORM,
    );
    let next = next_after(
        &record,
        &Branch::Unicast,
        AttemptNumber::FIRST,
        &attempt_timeout(),
        now,
        &BackoffDraw::UNIFORM,
    );

    assert_eq!(of_current, Next::StopAndRetryAt(one_second_after(now)));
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

    let free = next_after(
        &fixture.record().await,
        &Branch::Unicast,
        AttemptNumber::FIRST,
        &attempt_timeout(),
        fixture.clock.now(),
        &BackoffDraw::UNIFORM,
    );
    assert_eq!(
        free,
        Next::StopAndRetryAt(one_second_after(fixture.clock.now()))
    );

    for record in [pending, cancelled] {
        let next = next_after(
            &record,
            &Branch::Unicast,
            AttemptNumber::FIRST,
            &attempt_timeout(),
            fixture.clock.now(),
            &BackoffDraw::UNIFORM,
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
        &Branch::Unicast,
        AttemptNumber::FIRST,
        &failed(OutcomeCode::DeadlineExceeded),
        fixture.clock.now(),
        &BackoffDraw::UNIFORM,
    );

    assert_eq!(next, Next::Final);
}

fn progress_timeout() -> Outcome {
    Outcome {
        code: OutcomeCode::ResponderFailed.into(),
        detail_code: PROGRESS_TIMEOUT.to_owned(),
        ..Outcome::default()
    }
}

#[tokio::test]
async fn a_progress_timeout_the_policy_retries_stops_the_attempt_and_schedules_the_next_one() {
    let fixture = CallFixture::running_with(LONG_TIMEOUT, retries_failures).await;
    let record = fixture.record().await;
    let now = fixture.clock.now();

    let next = next_after(
        &record,
        &Branch::Unicast,
        AttemptNumber::FIRST,
        &progress_timeout(),
        now,
        &BackoffDraw::UNIFORM,
    );

    assert_eq!(next, Next::StopAndRetryAt(one_second_after(now)));
}

#[tokio::test]
async fn a_progress_timeout_of_an_at_most_once_call_stops_the_attempt_and_is_never_retried() {
    let fixture =
        CallFixture::running_with(LONG_TIMEOUT, retrying(3, &[RetryOn::ResponderFailed])).await;
    let record = fixture.record().await;

    let next = next_after(
        &record,
        &Branch::Unicast,
        AttemptNumber::FIRST,
        &progress_timeout(),
        fixture.clock.now(),
        &BackoffDraw::UNIFORM,
    );

    assert_eq!(next, stops_with(progress_timeout()));
}

#[tokio::test]
async fn a_progress_timeout_is_retried_as_a_responder_failure_and_not_as_an_attempt_timeout() {
    let fixture = CallFixture::running_with(LONG_TIMEOUT, retries_attempt_timeouts).await;
    let record = fixture.record().await;

    let next = next_after(
        &record,
        &Branch::Unicast,
        AttemptNumber::FIRST,
        &progress_timeout(),
        fixture.clock.now(),
        &BackoffDraw::UNIFORM,
    );

    assert_eq!(next, stops_with(progress_timeout()));
}

#[tokio::test]
async fn an_attempt_timeout_is_not_retried_by_a_policy_that_lists_only_responder_failures() {
    let fixture = CallFixture::running_with(LONG_TIMEOUT, retries_failures).await;
    let record = fixture.record().await;

    let next = next_after(
        &record,
        &Branch::Unicast,
        AttemptNumber::FIRST,
        &attempt_timeout(),
        fixture.clock.now(),
        &BackoffDraw::UNIFORM,
    );

    assert_eq!(next, stops_with(attempt_timeout()));
}

#[tokio::test]
async fn a_progress_timeout_after_the_last_attempt_stops_the_attempt_with_the_failure_pending() {
    let fixture = CallFixture::running_with(LONG_TIMEOUT, |policy| {
        at_least_once(0)(policy);
        retrying(1, &[RetryOn::ResponderFailed])(policy);
    })
    .await;
    let record = fixture.record().await;

    let next = next_after(
        &record,
        &Branch::Unicast,
        AttemptNumber::FIRST,
        &progress_timeout(),
        fixture.clock.now(),
        &BackoffDraw::UNIFORM,
    );

    assert_eq!(next, stops_with(progress_timeout()));
}

#[tokio::test]
async fn a_progress_timeout_of_an_attempt_that_is_no_longer_the_current_one_is_never_retried() {
    let fixture = CallFixture::running_with(LONG_TIMEOUT, retries_failures).await;
    let record = fixture.record().await;

    let next = next_after(
        &record,
        &Branch::Unicast,
        AttemptNumber::try_from(2).expect("two is an attempt number"),
        &progress_timeout(),
        fixture.clock.now(),
        &BackoffDraw::UNIFORM,
    );

    assert_eq!(next, stops_with(progress_timeout()));
}

#[tokio::test]
async fn only_a_policy_that_allows_a_second_attempt_allows_retries() {
    let mut allowed = Vec::new();
    for max_attempts in [0, 1, 2] {
        let fixture = CallFixture::running_with(LONG_TIMEOUT, |policy| {
            retrying(max_attempts, &[RetryOn::ResponderFailed])(policy);
        })
        .await;
        allowed.push(allows_retries(&fixture.record().await));
    }
    let without_a_rule =
        CallFixture::running_with(LONG_TIMEOUT, |policy| policy.retry = None).await;

    assert_eq!(allowed, [false, false, true]);
    assert!(!allows_retries(&without_a_rule.record().await));
}

fn two_branches(record: &mut CallRecord) {
    let template = record.branches[0].clone();
    record.branches = ["east", "west"]
        .into_iter()
        .map(|name| BranchRecord {
            scheduled_retries: Vec::new(),
            branch: Branch::Group(name.parse().expect("the test group name is valid")),
            ..template.clone()
        })
        .collect();
}

fn group_branch(name: &str) -> Branch {
    Branch::Group(name.parse().expect("the test group name is valid"))
}

#[tokio::test]
async fn a_branch_is_retried_by_its_own_budget_and_never_by_another_branchs() {
    let fixture = CallFixture::running_with(LONG_TIMEOUT, retries_failures).await;
    let mut record = fixture.record().await;
    two_branches(&mut record);
    record.branches[0].retries = 2;
    let now = fixture.clock.now();

    let spent = next_after(
        &record,
        &group_branch("east"),
        AttemptNumber::FIRST,
        &failed(OutcomeCode::ResponderFailed),
        now,
        &BackoffDraw::UNIFORM,
    );
    let fresh = next_after(
        &record,
        &group_branch("west"),
        AttemptNumber::FIRST,
        &failed(OutcomeCode::ResponderFailed),
        now,
        &BackoffDraw::UNIFORM,
    );

    assert_eq!(spent, Next::Final, "east used its two retries");
    assert_eq!(fresh, Next::RetryAt(one_second_after(now)));
}

#[tokio::test]
async fn a_branch_that_has_moved_on_to_another_attempt_is_not_retried_for_the_old_one() {
    let fixture = CallFixture::running_with(LONG_TIMEOUT, retries_failures).await;
    let mut record = fixture.record().await;
    two_branches(&mut record);
    record.branches[0].current_attempt = AttemptNumber::try_from(2).expect("attempt 2 is a number");
    let now = fixture.clock.now();

    let moved_on = next_after(
        &record,
        &group_branch("east"),
        AttemptNumber::FIRST,
        &failed(OutcomeCode::ResponderFailed),
        now,
        &BackoffDraw::UNIFORM,
    );
    let current = next_after(
        &record,
        &group_branch("west"),
        AttemptNumber::FIRST,
        &failed(OutcomeCode::ResponderFailed),
        now,
        &BackoffDraw::UNIFORM,
    );

    assert_eq!(moved_on, Next::Final);
    assert_eq!(current, Next::RetryAt(one_second_after(now)));
}

#[tokio::test]
async fn a_pending_outcome_of_one_branch_does_not_stop_another_branch_retrying() {
    let fixture = CallFixture::running_with(LONG_TIMEOUT, retries_failures).await;
    let mut record = fixture.record().await;
    two_branches(&mut record);
    record.branches[0].pending_outcome = Some(failed(OutcomeCode::Cancelled));
    let now = fixture.clock.now();

    let pending = next_after(
        &record,
        &group_branch("east"),
        AttemptNumber::FIRST,
        &failed(OutcomeCode::ResponderFailed),
        now,
        &BackoffDraw::UNIFORM,
    );
    let free = next_after(
        &record,
        &group_branch("west"),
        AttemptNumber::FIRST,
        &failed(OutcomeCode::ResponderFailed),
        now,
        &BackoffDraw::UNIFORM,
    );

    assert_eq!(pending, Next::Final);
    assert_eq!(free, Next::RetryAt(one_second_after(now)));
}

#[tokio::test]
async fn an_attempt_timeout_of_a_branch_stops_it_with_the_retry_scheduled_beside_it() {
    let fixture = CallFixture::running_with(LONG_TIMEOUT, retries_attempt_timeouts).await;
    let mut record = fixture.record().await;
    two_branches(&mut record);
    let now = fixture.clock.now();

    let next = next_after(
        &record,
        &group_branch("west"),
        AttemptNumber::FIRST,
        &attempt_timeout(),
        now,
        &BackoffDraw::UNIFORM,
    );

    assert_eq!(next, Next::StopAndRetryAt(one_second_after(now)));
}

#[tokio::test]
async fn a_branch_the_record_does_not_hold_is_never_retried() {
    let fixture = CallFixture::running_with(LONG_TIMEOUT, retries_failures).await;
    let mut record = fixture.record().await;
    two_branches(&mut record);

    let unicast = next_after(
        &record,
        &Branch::Unicast,
        AttemptNumber::FIRST,
        &failed(OutcomeCode::ResponderFailed),
        fixture.clock.now(),
        &BackoffDraw::UNIFORM,
    );
    let other = next_after(
        &record,
        &group_branch("north"),
        AttemptNumber::FIRST,
        &failed(OutcomeCode::ResponderFailed),
        fixture.clock.now(),
        &BackoffDraw::UNIFORM,
    );

    assert_eq!(unicast, Next::Final);
    assert_eq!(other, Next::Final);
}
