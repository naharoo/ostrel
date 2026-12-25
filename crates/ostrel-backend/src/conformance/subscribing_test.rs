use super::*;

const WIRED: &str = include_str!("mod.rs");

#[test]
fn a_backend_that_publishes_nothing_skips_the_tests_that_subscribe_and_runs_the_rest() {
    for test in NEED_A_SUBSCRIPTION {
        assert!(skips(false, test), "{test}");
    }
    assert!(!skips(false, "f1_now_is_monotonic_non_decreasing"));
}

#[test]
fn a_backend_that_publishes_notifications_skips_nothing() {
    for test in NEED_A_SUBSCRIPTION {
        assert!(!skips(true, test), "{test}");
    }
}

/// The exact set a Backend that publishes nothing skips, pinned name by name: a new test that subscribes
/// must be added here knowingly, so it can never count as passed on such a Backend by mere omission.
const PINNED: &[&str] = &[
    "f102_the_first_pending_outcome_wins_except_that_a_cancel_replaces_a_timeout",
    "f105_only_progress_reports_rearm_the_progress_entry",
    "f111_contract_changes_are_published_on_the_contracts_channel",
    "f118_a_claimed_invocation_carries_the_call_and_records_its_attempt_running",
    "f120_an_attempt_or_progress_timeout_without_retry_stops_the_attempt_with_a_pending_outcome",
    "f121_the_deadline_of_a_running_call_stops_its_attempt_with_deadline_exceeded_pending",
    "f122_a_failure_the_core_decides_completes_the_call_or_ends_the_attempt",
    "f124_cancel_rejects_a_long_reason_and_keeps_the_first_cancel_of_a_running_call",
    "f126_a_queue_expiry_completes_the_queued_call_with_the_cores_outcome",
    "f128_notify_publishes_on_its_channel_and_unsubscribe_stops_delivery",
    "f15_membership_changes_are_published_on_the_membership_channel",
    "f150_wait_moves_an_admitted_call_to_waiting_and_reschedules_a_waiting_one",
    "f151_a_responder_that_appears_takes_the_waiting_call_exactly_once",
    "f182_a_cancel_by_key_executed_twice_or_whose_answer_was_lost_takes_effect_once",
    "f183_every_cause_that_stops_an_attempt_tells_the_node_holding_it_its_reason",
    "f184_a_subscriber_that_missed_the_event_still_learns_the_reason_from_its_heartbeat",
    "f185_the_events_of_one_attempt_arrive_in_the_order_its_reasons_came",
    "f186_a_retry_and_a_redelivery_publish_each_state_they_put_the_call_in",
    "f187_an_attempt_stopped_for_a_retry_and_a_retry_before_a_claim_publish_their_changes",
    "f188_waiting_and_the_unassigned_queue_publish_the_changes_they_make",
    "f189_a_broadcast_publishes_its_dispatch_its_decision_and_the_cancel_of_its_branches",
    "f204_a_dropped_subscription_leaves_the_other_subscriptions_of_its_channels_delivering",
    "f218_a_cancel_at_or_after_the_call_deadline_leaves_deadline_exceeded_where_a_timer_had_stopped_the_attempt",
    "f236_a_response_over_the_cached_result_limit_is_read_whole_and_a_branch_end_announces_itself_on_the_call_channel",
    "f237_the_step_that_decides_a_broadcast_announces_the_call_once_whether_or_not_a_branch_ended",
    "f243_one_progress_call_announces_a_call_once_however_many_of_its_branches_reported",
    "f244_the_events_of_a_channel_arrive_in_the_order_their_publishing_calls_returned",
    "f25_dispatch_queues_the_call_and_publishes_enqueued",
    "f263_an_entry_delivered_twice_announces_and_stamps_once_and_a_report_of_an_ended_attempt_changes_nothing",
    "f30_the_unassigned_queue_is_claimable_by_any_group_once",
    "f322_a_reselection_that_names_a_branch_the_same_or_no_group_queue_a_continuation_or_a_time_out_of_range_is_invalid_and_writes_nothing",
    "f325_a_reselection_announces_the_invocation_to_the_group_it_entered",
    "f335_a_stream_idle_resolve_stops_the_attempt_of_a_running_call_with_idle_timeout_pending",
    "f338_a_stream_interrupted_resolve_stops_the_attempt_of_a_running_call_and_is_applied_once",
    "f34_the_first_result_of_an_attempt_wins",
    "f342_a_stream_violated_resolve_stops_the_attempt_of_a_running_call_with_the_outcome_the_core_decided_pending",
    "f35_a_late_completion_of_an_older_attempt_wins_if_it_is_first",
    "f38_a_redelivery_returns_the_call_to_the_queue_of_its_group_as_the_next_attempt",
    "f39_every_final_end_of_a_running_call_releases_its_expiry_entries",
    "f41_a_broadcast_collects_by_all_first_ok_and_quorum_with_their_early_exits",
    "f43_progress_renews_the_attempt_lease_and_rehomes_the_attempt",
    "f433_dispatch_and_claim_uses_one_credit_and_wakes_nobody_with_a_queue_notification",
    "f45_cancelling_an_unclaimed_call_completes_it_cancelled_without_executing",
    "f46_cancelling_a_running_call_stops_its_attempt_and_tells_the_attempts_node",
    "f47_cancelling_a_finished_call_changes_nothing_and_returns_its_outcome",
    "f472_a_subscription_whose_inbox_dropped_events_ends_what_it_kept_with_resumed",
    "f48_cancel_by_key_cancels_the_call_its_record_names_within_its_scope",
    "f51_an_append_sent_again_is_a_duplicate_that_adds_no_entry_and_no_activity",
    "f52_a_seq_that_is_neither_the_next_nor_a_duplicate_is_a_conflict_that_writes_nothing",
    "f58_an_append_to_a_call_that_ended_is_closed_and_what_was_appended_stays_readable",
    "f64_every_documented_event_is_published",
    "f64_stream_activity_is_published_for_each_direction_on_the_channel_of_its_call",
    "f74_call_deadline_completes_an_admitted_call_with_deadline_exceeded",
    "f82_a_grant_is_published_and_stream_state_reflects_it_at_once",
    "f88_a_cancel_or_the_deadline_while_the_next_attempt_waits_leaves_the_call_running_until_the_stopping_attempt_ends",
];

#[test]
fn the_tests_that_subscribe_are_exactly_the_pinned_set_and_every_one_is_of_the_catalogue() {
    assert_eq!(NEED_A_SUBSCRIPTION, PINNED);
    let mut sorted = NEED_A_SUBSCRIPTION.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(
        sorted.len(),
        NEED_A_SUBSCRIPTION.len(),
        "a name is listed twice"
    );
    for test in NEED_A_SUBSCRIPTION {
        assert!(
            WIRED.contains(&format!("            {test},\n")),
            "{test} is not wired by the full arm"
        );
    }
}
