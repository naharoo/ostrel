//! The conformance suite: the executable specification every Backend adapter must pass, with the fixture and
//! fault injection its tests use.
//!
//! An adapter runs the suite from its own tests with a [`BackendFactory`] and [`run_conformance!`]. Each
//! catalogue test is a public `async fn` named with its immutable catalogue code (`f1_…`), so the catalogue
//! maps one-to-one to tests.
//!
//! [`run_conformance!`]: crate::run_conformance

mod admission;
mod admission_codes;
mod audit;
mod broadcast;
mod call_listing;
mod cancel_by_key;
mod cancellation;
mod claim;
mod claim_bound;
mod claim_passed_over;
mod cluster_counts;
mod completion;
mod continuations;
mod contracts;
mod deadline_pending;
mod dedup;
mod dispatch;
mod dispatch_span_ids;
mod event_stream;
mod events;
mod every_method;
mod expiry;
mod expiry_claims;
mod factory;
mod fault_tolerance;
mod faults;
mod faulty_backend;
mod fixture;
mod forwarded_token;
mod group_concurrency;
mod invocation_fields;
mod membership;
mod meta;
mod move_identity;
mod move_led_to;
mod move_sampled;
mod moves;
mod nodes;
mod notifications;
mod progress;
mod progress_time;
mod quotas;
#[cfg(test)]
mod recording_backend;
mod redelivered;
mod reselection;
mod resolution;
mod results;
mod retrying;
mod revision_retention;
mod sampler_lease;
mod samples;
mod scenarios;
mod scheduled_retries;
mod span_ids;
mod stale_continuations;
mod streams;
mod superseded_branch;
mod superseding;
mod trace_user_attributes;
mod unclaimed_attempt_ends;
mod unclaimed_failures;
mod waiting;

use std::num::NonZeroU32;
use std::time::Duration;

pub use admission::{
    f17_admit_creates_an_admitted_call_with_its_dispatch_and_call_deadline_entries,
    f72_admit_replayed_by_call_id_returns_the_same_admission,
    f74_call_deadline_completes_an_admitted_call_with_deadline_exceeded,
    f115_admit_rejects_a_call_its_record_contradicts_or_a_reused_call_id,
};
pub use audit::{
    f70_appended_audit_events_are_listed_newest_first_with_every_field,
    f359_an_audit_listing_by_action_returns_only_that_action,
    f360_an_audit_listing_since_a_time_includes_that_time_and_nothing_before,
    f361_an_audit_cursor_holds_across_an_append_and_the_last_page_has_no_next,
    f362_an_audit_cursor_that_was_not_handed_out_is_invalid,
    f363_an_audit_event_is_absent_once_its_retention_has_passed_without_a_sweep,
    f364_the_audit_sweep_deletes_only_expired_events_up_to_its_batch,
    f365_an_audit_append_deletes_what_retention_has_expired,
    f367_an_audit_event_without_an_id_or_an_action_is_refused_and_nothing_is_kept,
    f369_audit_events_are_listed_in_the_order_they_were_appended_whatever_time_they_carry,
    f370_an_audit_event_dated_beyond_the_bound_past_backend_time_is_refused,
    f371_an_audit_listing_examines_a_bounded_number_of_entries_and_hands_out_a_cursor_to_go_on,
    f374_an_audit_event_dated_past_backend_time_is_kept_until_its_own_time_has_passed_retention,
    f375_an_audit_listing_does_not_examine_entries_appended_before_the_oldest_it_could_return,
};
pub use broadcast::{
    f41_a_broadcast_collects_by_all_first_ok_and_quorum_with_their_early_exits,
    f83_a_broadcast_waits_backend_driven_and_a_reaper_dispatches_it_when_members_appear,
    f92_a_waiting_broadcast_is_rescheduled_from_waiting_to_waiting_and_ends_without_responders,
    f95_at_the_deadline_a_broadcast_is_incomplete_with_its_branches_never_a_bare_deadline_exceeded,
    f172_a_broadcast_dispatch_makes_one_branch_per_group_each_claimed_in_its_own_group,
    f173_a_branch_retries_redelivers_and_stops_alone,
    f174_the_decided_outcome_stands_while_the_rest_of_the_branches_end,
    f175_a_cancel_decides_a_broadcast_cancelled_with_its_branches,
    f176_dispatch_rejects_the_targets_a_broadcast_cannot_take,
    f177_a_collect_decision_or_dispatch_sent_again_or_raced_takes_effect_once,
    f178_a_broadcast_holds_one_slot_and_one_dedup_record_until_the_call_ends,
    f179_a_broadcast_caches_the_decided_results_together_against_the_size_limit,
    f180_a_branch_still_running_when_the_collect_is_decided_is_decided_as_unknown_with_its_attempt,
    f181_an_incomplete_broadcast_completes_its_dedup_record_when_its_last_branch_ends,
    f223_a_broadcast_failed_incomplete_before_its_dispatch_ends_incomplete_with_no_branch_and_keeps_its_key,
    f224_a_broadcast_whose_deadline_comes_before_its_dispatch_ends_incomplete_with_no_branch,
    f228_the_deadline_makes_the_branch_of_a_broadcast_a_timer_stopped_deadline_exceeded,
    f229_a_cancel_before_the_deadline_replaces_the_pending_outcome_a_timer_set_on_a_branch,
    f230_a_cancel_at_or_after_the_deadline_leaves_a_branch_a_timer_stopped_deadline_exceeded,
    f231_a_waiting_broadcast_failed_incomplete_ends_at_once_where_any_other_failure_waits_for_the_end_of_the_wait,
    f232_the_results_of_the_branches_that_ended_are_readable_while_the_broadcast_runs_in_the_order_of_the_dispatch,
    f233_a_branch_that_retried_is_read_once_with_its_final_outcome_and_not_while_it_backs_off,
    f234_once_the_collect_is_decided_the_read_is_the_decided_snapshot_which_a_late_result_does_not_change,
    f235_a_call_that_is_not_a_dispatched_broadcast_has_no_ended_branch_and_an_unknown_call_has_no_record,
    f236_a_response_over_the_cached_result_limit_is_read_whole_and_a_branch_end_announces_itself_on_the_call_channel,
    f237_the_step_that_decides_a_broadcast_announces_the_call_once_whether_or_not_a_branch_ended,
    f238_a_branch_read_before_the_decision_has_the_outcome_and_the_response_the_decision_and_the_stored_result_carry,
    f239_the_progress_a_broadcast_records_is_the_latest_report_of_any_of_its_branches,
    f240_a_branch_that_retries_keeps_the_report_it_made_until_its_new_attempt_reports,
    f241_a_stopping_attempt_and_a_branch_the_decision_stopped_still_report_and_an_ended_attempt_does_not,
    f242_the_groups_a_reader_already_has_are_not_read_again_and_the_rest_keep_their_order,
    f243_one_progress_call_announces_a_call_once_however_many_of_its_branches_reported,
    f244_the_events_of_a_channel_arrive_in_the_order_their_publishing_calls_returned,
    f280_the_branches_of_a_broadcast_that_report_with_one_id_make_two_reports,
    f316_at_the_call_deadline_the_pending_end_of_another_attempt_of_a_branch_that_is_no_result_becomes_deadline_exceeded,
    f317_at_the_call_deadline_the_pending_end_of_another_attempt_of_a_branch_that_is_a_produced_result_stays,
    f318_one_microsecond_before_the_call_deadline_the_end_of_the_stopping_attempt_ends_the_branch_with_the_end_of_another_attempt,
    f353_a_broadcast_hands_its_token_to_every_branch_and_deletes_it_when_the_call_becomes_terminal,
    f356_a_claim_of_a_branch_sent_again_hands_out_the_token_while_the_broadcast_runs_and_none_once_it_ended,
    f358_a_claim_of_a_branch_that_ended_hands_out_no_token_while_another_branch_still_runs,
};
pub use call_listing::{
    f129_calls_lists_the_calls_matching_every_field_of_its_filter_by_call_id,
    f130_a_non_terminal_listing_of_one_finds_a_live_call_of_the_op_among_completed_ones,
    f131_calls_pages_by_cursor_and_rejects_a_cursor_it_did_not_hand_out,
    f195_calls_lists_the_calls_waiting_for_the_responder_of_an_op_page_by_page,
    f368_calls_since_a_time_lists_the_calls_admitted_at_or_after_it_and_no_earlier_one,
};
pub use cancel_by_key::{
    f48_cancel_by_key_cancels_the_call_its_record_names_within_its_scope,
    f182_a_cancel_by_key_executed_twice_or_whose_answer_was_lost_takes_effect_once,
};
pub use cancellation::{
    f45_cancelling_an_unclaimed_call_completes_it_cancelled_without_executing,
    f46_cancelling_a_running_call_stops_its_attempt_and_tells_the_attempts_node,
    f47_cancelling_a_finished_call_changes_nothing_and_returns_its_outcome,
    f89_an_ignored_cancel_ends_at_the_stop_grace_when_configured_and_never_otherwise,
    f102_the_first_pending_outcome_wins_except_that_a_cancel_replaces_a_timeout,
    f124_cancel_rejects_a_long_reason_and_keeps_the_first_cancel_of_a_running_call,
    f218_a_cancel_at_or_after_the_call_deadline_leaves_deadline_exceeded_where_a_timer_had_stopped_the_attempt,
    f219_a_cancel_before_the_call_deadline_replaces_a_timers_pending_outcome_and_the_deadline_then_keeps_it,
    f225_the_end_of_an_attempt_a_timer_stopped_at_or_after_the_call_deadline_completes_the_call_deadline_exceeded_before_the_reaper_ran,
    f226_the_end_of_an_attempt_a_timer_stopped_before_the_call_deadline_keeps_the_timers_outcome_and_a_winning_result_after_it_wins,
    f227_a_cancel_at_or_after_the_call_deadline_of_a_call_with_no_pending_outcome_ends_it_cancelled,
};
pub use claim::{
    f26_claim_returns_at_most_max_invocations_oldest_first,
    f27_claim_takes_from_every_op_of_the_registration_in_turn,
    f32_two_claimers_never_get_the_same_invocation,
    f33_claim_creates_the_attempt_lease_attempt_timeout_and_progress_entries,
    f76_claim_never_hands_out_an_invocation_of_a_terminal_call,
    f80_claim_invocations_replayed_by_claim_id_returns_the_same_invocations,
    f117_claim_takes_only_for_the_claimers_live_registration_and_rejects_bad_requests,
    f118_a_claimed_invocation_carries_the_call_and_records_its_attempt_running,
};
pub use claim_passed_over::{
    f327_a_claim_over_an_invocation_that_avoids_its_session_takes_nothing_and_says_it_passed_over,
    f328_a_claim_that_finds_nothing_for_anyone_says_it_passed_over_nothing,
    f329_a_claim_that_took_one_invocation_and_passed_over_another_says_both,
    f330_a_claim_sent_again_answers_what_the_first_answered_it_passed_over,
};
pub use cluster_counts::{
    f394_the_counts_of_a_backend_that_holds_nothing_are_empty,
    f395_a_call_is_in_flight_from_its_admission_until_every_way_it_can_end,
    f396_a_call_whose_attempt_runs_stays_in_flight_until_its_result_or_the_loss_of_its_lease,
    f397_a_queue_holds_an_invocation_from_its_dispatch_until_a_claim_a_cancel_the_deadline_or_its_queue_expiry,
    f398_a_registration_counts_for_each_op_it_serves_until_it_ends_or_its_lease_has_passed,
    f399_a_registration_whose_lease_has_passed_is_not_counted_with_or_without_a_sweep,
    f400_a_broadcast_is_one_call_in_flight_and_one_invocation_in_the_queue_of_each_branch,
};
pub use completion::{
    f34_the_first_result_of_an_attempt_wins, f36_a_result_after_the_final_one_is_already_completed,
    f39_every_final_end_of_a_running_call_releases_its_expiry_entries,
    f81_complete_replayed_exactly_returns_the_original_completion,
    f119_a_non_winning_result_of_the_current_attempt_ends_the_call_as_next_decides,
    f125_a_declared_error_is_returned_readable_and_a_malformed_one_is_refused,
};
pub use contracts::{
    f2_put_revision_first_write_is_revision_1_at_seq_1,
    f3_put_revision_with_the_latest_content_hash_is_unchanged,
    f4_put_revision_with_a_stale_expect_seq_is_a_seq_mismatch,
    f5_contracts_since_returns_the_latest_state_of_contracts_changed_after_it,
    f6_delete_contract_removes_its_revisions_and_reports_it_deleted,
    f7_revisions_lists_a_contract_history_oldest_first,
    f8_concurrent_pushes_at_the_same_seq_write_exactly_one,
    f106_deleting_a_deleted_contract_is_unchanged_and_an_unknown_one_is_invalid,
    f107_a_contract_pushed_after_its_deletion_continues_its_revision_numbers,
    f111_contract_changes_are_published_on_the_contracts_channel,
};
pub use dedup::{
    f22_dedup_admits_a_new_call_attaches_an_equal_request_and_conflicts_with_another,
    f24_an_expired_dedup_record_is_treated_absent,
    f49_the_deadline_of_a_running_call_keeps_the_dedup_record_in_flight_until_it_stops,
    f79_an_attempt_timeout_keeps_the_dedup_record_in_flight_until_the_stop_completes,
    f138_a_final_outcome_keeps_or_releases_the_dedup_record_by_its_code,
    f139_a_completed_idempotent_call_keeps_its_result_until_its_record_expires,
    f140_an_admit_sent_again_with_the_same_call_id_replays_its_dedup_answer,
    f141_parallel_admits_of_one_key_make_exactly_one_call,
    f142_admit_rejects_a_dedup_claim_its_record_does_not_back,
    f143_dedup_record_reads_the_record_of_an_op_scope_and_key_and_sweep_deletes_the_expired,
    f144_a_lost_answer_and_a_duplicated_admit_make_one_call,
    f145_a_completed_record_attaches_with_its_cached_flag_by_the_size_of_the_result,
    f196_a_duplicate_of_a_call_in_backoff_or_waiting_for_a_responder_attaches_and_starts_nothing,
};
pub use dispatch::{
    f25_dispatch_queues_the_call_and_publishes_enqueued,
    f31_an_unclaimed_invocation_expires_into_a_claimable_queue_entry,
    f116_dispatch_is_precondition_checked_and_rejects_targets_the_call_cannot_take,
};
pub use event_stream::{
    f183_every_cause_that_stops_an_attempt_tells_the_node_holding_it_its_reason,
    f184_a_subscriber_that_missed_the_event_still_learns_the_reason_from_its_heartbeat,
    f185_the_events_of_one_attempt_arrive_in_the_order_its_reasons_came,
    f186_a_retry_and_a_redelivery_publish_each_state_they_put_the_call_in,
    f187_an_attempt_stopped_for_a_retry_and_a_retry_before_a_claim_publish_their_changes,
    f188_waiting_and_the_unassigned_queue_publish_the_changes_they_make,
    f189_a_broadcast_publishes_its_dispatch_its_decision_and_the_cancel_of_its_branches,
};
pub use every_method::{MethodCall, call_every_method};
pub use expiry::{
    f59_a_claimed_expiry_entry_is_hidden_for_its_claim_ttl_and_reappears_unless_acked,
    f60_parallel_reapers_never_both_transition_an_expired_entry,
    f61_ack_expired_removes_entries_without_acting_on_their_subjects,
    f62_sweep_removes_only_expired_records_of_its_kind,
    f63_every_record_is_absent_once_expired_without_a_sweep,
    f73_the_dispatch_watchdog_dispatches_a_call_its_admitting_node_left_admitted,
    f99_a_queue_expiry_at_the_deadline_defers_to_deadline_handling,
    f103_a_queue_expiry_handled_after_the_deadline_defers_to_deadline_handling,
    f126_a_queue_expiry_completes_the_queued_call_with_the_cores_outcome,
};
pub use factory::BackendFactory;
pub use fault_tolerance::{
    f66_methods_retried_after_the_backend_was_unavailable_take_effect_once,
    f67_a_claim_whose_node_died_before_sending_it_ends_by_the_attempt_lease,
    f68_duplicated_method_invocations_have_no_double_effect,
};
pub use faults::{Faults, Hold, InjectedFault};
pub use faulty_backend::FaultyBackend;
pub use fixture::{ConformanceFixture, conformance_start};
pub use group_concurrency::{
    f28_group_max_in_flight_is_enforced_exactly_across_parallel_claimers,
    f30_the_unassigned_queue_is_claimable_by_any_group_once,
    f71_the_group_in_flight_set_returns_to_what_runs_after_every_end_of_an_attempt,
    f91_two_ops_of_one_registration_are_limited_each_by_its_own_limit,
    f164_an_unassigned_invocation_with_allowed_groups_is_claimable_by_those_groups_only,
    f165_an_unassigned_invocation_expires_ends_with_its_call_and_avoids_a_session_like_a_group_queue,
    f166_a_group_claims_from_the_unassigned_queue_up_to_its_own_limit,
    f167_admit_rejects_a_group_limit_it_cannot_enforce,
    f168_a_claim_sent_again_holds_one_place_and_an_end_executed_twice_frees_one,
    f169_an_attempt_whose_lease_has_passed_does_not_count_and_a_renewed_lease_does,
    f170_a_time_beyond_the_backend_time_range_is_invalid_and_writes_nothing,
    f171_the_next_attempt_ending_without_winning_while_an_older_one_stops_keeps_every_place_truthful,
    f201_members_reports_how_many_attempts_of_the_op_run_in_each_group,
};
pub use membership::{
    f10_register_is_idempotent_by_reg_id,
    f11_registering_again_rebinds_the_registration_to_its_new_session_and_node,
    f12_renew_extends_the_lease_of_live_registrations,
    f13_an_expired_registration_is_absent_from_members_without_a_sweep,
    f14_deregister_removes_the_registration,
    f15_membership_changes_are_published_on_the_membership_channel,
    f16_advertised_credits_are_reflected_in_members_and_registrations,
    f110_registering_a_live_reg_id_with_another_group_or_ops_is_a_conflict,
    f112_registrations_lists_live_registrations_by_filter_in_pages,
    f113_register_rejects_a_registration_without_ops_or_with_a_repeated_op,
    f137_a_registration_records_its_owning_client_and_only_that_client_may_rebind_it,
    f372_a_registrations_listing_filtered_by_node_lists_that_nodes_registrations_only,
    f373_a_registration_keeps_the_sdk_its_session_declared,
};
pub use meta::{
    f1_now_is_monotonic_non_decreasing, f114_migrate_sets_the_layout_version_idempotently,
};
pub use move_identity::{
    f245_a_move_names_the_op_pattern_and_admission_of_its_call_and_the_op_and_group_of_its_attempts,
    f246_a_move_of_a_broadcast_names_the_group_of_the_branch_whose_attempt_it_names,
};
pub use move_led_to::{
    f250_a_move_says_whether_the_end_of_an_attempt_led_to_a_retry_or_a_redelivery,
    f251_a_move_of_a_broadcast_branch_says_what_the_end_of_its_attempt_led_to,
};
pub use move_sampled::f382_a_move_says_whether_the_trace_of_its_call_is_sampled;
pub use moves::{
    f132_admit_says_whether_it_made_the_call_or_replayed_its_admission,
    f133_dispatch_reports_the_call_moving_from_admitted_to_queued,
    f134_complete_reports_the_attempt_and_call_it_ended_and_a_replay_reports_none,
    f135_resolve_reports_what_each_reason_ended_or_stopped,
    f136_cancel_reports_what_it_stopped_or_finished_and_a_repeat_reports_a_replay,
};
pub use nodes::{
    f9_node_heartbeat_keeps_a_node_listed_until_its_node_lease_expires,
    f108_node_leave_removes_the_node_and_makes_its_node_lease_due_now,
    f109_leases_a_backend_cannot_represent_are_rejected,
};
pub use notifications::{
    f64_every_documented_event_is_published,
    f65_a_call_completes_end_to_end_by_polling_with_notifications_dropped,
    f128_notify_publishes_on_its_channel_and_unsubscribe_stops_delivery,
    f204_a_dropped_subscription_leaves_the_other_subscriptions_of_its_channels_delivering,
};
pub use progress::{
    f43_progress_renews_the_attempt_lease_and_rehomes_the_attempt,
    f44_progress_of_an_ended_attempt_is_gone, f105_only_progress_reports_rearm_the_progress_entry,
    f123_progress_rejects_an_unusable_lease_and_never_rearms_a_stopping_attempt,
    f200_only_the_session_that_holds_the_registration_an_attempt_was_claimed_through_may_renew_or_rehome_it,
    f202_a_session_whose_registration_lease_lapsed_no_longer_holds_an_attempt_claimed_through_it,
    f209_an_acknowledgement_leaves_a_progress_entry_a_report_re_armed_after_its_claim,
    f220_a_client_that_registers_the_lapsed_reg_id_of_another_does_not_hold_the_attempts_claimed_through_it,
    f221_a_client_that_registers_the_deregistered_reg_id_of_another_does_not_hold_the_attempts_claimed_through_it,
    f222_the_client_that_owns_a_lapsed_reg_id_registers_it_again_and_holds_its_attempts,
};
pub use progress_time::{
    f260_a_progress_report_is_stamped_with_the_time_the_backend_records_it_and_no_other,
    f261_two_reports_of_equal_content_are_two_reports_and_the_later_has_the_later_time,
    f262_a_progress_entry_sent_again_keeps_the_time_of_its_first_recording,
    f263_an_entry_delivered_twice_announces_and_stamps_once_and_a_report_of_an_ended_attempt_changes_nothing,
    f279_a_report_id_of_one_attempt_is_a_new_report_on_the_next_attempt_of_the_branch,
};
pub use quotas::{
    f18_a_rate_quota_admits_exactly_its_burst_under_50_parallel_admits,
    f19_a_concurrency_slot_is_released_when_its_call_is_terminal,
    f20_a_concurrency_slot_of_a_missing_or_terminal_call_is_pruned_and_never_released_by_time,
    f21_a_throttled_admit_writes_nothing_and_a_later_refusal_leaves_the_earlier_quotas_unconsumed,
    f23_a_dedup_attach_consumes_rate_and_not_concurrency,
    f146_a_rate_quota_follows_gcra_exactly_at_the_burst_and_the_steady_rate,
    f147_admit_rejects_quota_terms_it_cannot_enforce,
    f148_a_lost_answer_never_consumes_a_quota_twice,
    f149_sweep_deletes_the_rate_state_that_cannot_throttle_any_more,
    f199_a_keyed_call_refused_by_a_full_concurrency_key_writes_no_call_no_record_and_no_answer,
};
pub use redelivered::f383_the_record_says_whether_the_end_of_an_attempt_led_to_a_redelivery;
pub use reselection::{
    f319_a_reselected_invocation_leaves_the_queue_of_its_group_for_the_queue_of_another_whole,
    f320_a_reselection_is_stale_before_the_queue_expiry_at_the_deadline_after_a_claim_for_another_attempt_and_when_sent_again,
    f321_an_invocation_claimed_before_its_queue_expiry_is_not_reselected_and_one_reselected_before_it_cannot_be_claimed_from_its_old_group,
    f322_a_reselection_that_names_a_branch_the_same_or_no_group_queue_a_continuation_or_a_time_out_of_range_is_invalid_and_writes_nothing,
    f323_every_group_an_invocation_left_is_kept_in_order_and_a_new_attempt_starts_with_none,
    f324_a_reselection_moves_the_queue_entry_to_the_new_expiry_and_an_acknowledgement_of_the_old_one_leaves_it,
    f325_a_reselection_announces_the_invocation_to_the_group_it_entered,
    f326_twenty_reselections_of_one_invocation_apply_once,
    f332_an_acknowledgement_or_a_release_acts_on_an_entry_only_while_its_claim_is_the_holder_and_a_reselection_ends_that_hold,
};
pub use resolution::{
    f40_a_resolution_whose_target_has_moved_on_is_stale,
    f78_a_stopping_attempt_ends_by_its_result_a_cancel_ack_its_lease_or_its_stop_grace,
    f120_an_attempt_or_progress_timeout_without_retry_stops_the_attempt_with_a_pending_outcome,
    f121_the_deadline_of_a_running_call_stops_its_attempt_with_deadline_exceeded_pending,
    f122_a_failure_the_core_decides_completes_the_call_or_ends_the_attempt,
};
pub use results::f127_a_completed_call_keeps_its_result_for_its_result_retention;
pub use revision_retention::{
    f376_a_revision_within_the_retained_count_is_kept_whatever_its_age,
    f377_a_revision_beyond_the_count_is_kept_until_the_bound_has_passed_since_it_stopped_being_the_latest,
    f378_the_latest_revision_is_never_swept_however_old,
    f379_the_revisions_of_two_contracts_are_swept_independently,
    f380_a_revision_sweep_deletes_the_oldest_up_to_its_batch_and_a_second_finds_nothing_more,
    f381_a_revision_sweep_leaves_the_contracts_sequence_and_the_revision_numbers_as_they_were,
};
pub use sampler_lease::{
    f388_the_sampler_lease_is_granted_when_free_and_never_taken_from_a_live_holder,
    f389_a_holder_that_acquires_again_renews_its_lease_from_now_for_the_ttl_it_names,
    f390_a_sampler_lease_passes_on_exactly_when_its_ttl_has_passed,
    f391_a_release_passes_the_lease_on_at_once_and_a_release_by_a_non_holder_changes_nothing,
    f392_nodes_racing_for_the_sampler_lease_get_exactly_one_holder,
    f393_a_sampler_ttl_the_backend_cannot_represent_is_invalid_and_changes_nothing,
};
pub use scheduled_retries::f384_the_record_dates_each_retry_a_branch_scheduled_and_when_it_is_due;
pub use superseded_branch::f385_a_result_that_wins_a_branch_names_the_live_attempts_of_the_branch_it_superseded;
pub use trace_user_attributes::f387_the_record_keeps_the_user_attributes_the_spans_show_as_they_were_admitted;
pub use unclaimed_attempt_ends::f386_the_record_dates_the_queueing_of_each_attempt_and_the_end_of_one_nobody_claimed;
pub use waiting::{
    f100_a_waiting_call_whose_node_died_is_dispatched_by_a_reaper_once_a_responder_appears,
    f150_wait_moves_an_admitted_call_to_waiting_and_reschedules_a_waiting_one,
    f151_a_responder_that_appears_takes_the_waiting_call_exactly_once,
    f152_a_wait_expires_at_its_end_by_backend_time_and_exactly_one_reaper_ends_it,
    f153_the_deadline_cancel_and_failure_outrank_the_wait_and_remove_its_entry,
    f154_an_invocation_queued_for_a_responder_to_appear_expires_at_the_end_of_the_wait,
    f155_a_waiting_call_holds_its_concurrency_slot_until_it_ends,
    f156_a_waiting_call_keeps_its_dedup_record_in_flight_until_it_ends,
    f157_a_wait_whose_answer_was_lost_reports_a_replay_and_one_not_executed_changes_nothing,
    f158_a_dispatch_or_claim_of_a_waiting_call_whose_answer_was_lost_takes_effect_once,
};

pub use admission_codes::{
    f42_a_result_over_the_cache_limit_is_not_cached_but_the_call_keeps_it_for_its_retention,
    f93_a_dedup_attach_takes_no_concurrency_slot_and_the_slot_of_a_terminal_call_is_pruned,
    f98_a_replayed_admit_consumes_no_rate_and_a_throttled_admit_is_not_cached,
};
pub use claim_bound::{
    f270_a_claim_that_passes_over_the_bound_or_fewer_ahead_of_an_invocation_takes_it_and_does_not_stop,
    f271_a_claim_stops_at_the_bound_and_the_next_one_goes_on_from_its_continuation,
    f272_a_claim_behind_many_times_the_bound_reaches_the_invocation_after_one_claim_per_bound,
    f273_every_invocation_that_waited_behind_the_limit_of_its_group_is_claimed_once_oldest_first,
    f274_the_bound_of_one_op_leaves_another_op_of_the_registration_its_turn,
    f275_a_claim_sent_again_returns_the_same_answer_with_its_continuation,
    f276_fifty_parallel_claimers_behind_more_than_the_bound_claim_every_invocation_once,
    f278_a_claim_that_filled_its_max_keeps_nothing_and_the_next_one_starts_at_the_head,
    f282_an_invocation_behind_passed_over_entries_is_reached_in_one_claim_per_bound,
    f283_a_claim_after_a_chain_starts_at_the_head_and_takes_what_a_freed_place_lets_in,
    f284_a_backlog_that_grows_never_lets_a_newer_invocation_pass_an_older_one_that_a_freed_place_admits,
    f285_a_claim_id_sent_again_with_another_continuation_or_none_is_a_reused_id,
    f286_a_continuation_of_another_registration_or_a_garbled_one_is_invalid_and_writes_nothing,
    f287_a_continuation_whose_entry_left_the_queue_goes_on_after_its_place_and_not_from_the_head,
    f310_a_continuation_that_names_an_op_the_registration_no_longer_serves_is_invalid_and_writes_nothing,
    f311_a_continuation_that_names_a_queue_of_another_group_than_the_registrations_is_invalid_and_writes_nothing,
    f312_a_continuation_of_the_registration_with_something_after_its_position_is_invalid_and_writes_nothing,
    f313_a_continuation_whose_entry_left_a_queue_of_entries_queued_at_distinct_times_goes_on_after_its_time,
    f314_a_continuation_whose_entry_left_a_queue_of_entries_queued_at_one_time_goes_on_after_it_among_them,
    f315_a_queue_a_claim_read_to_its_end_is_not_read_again_by_the_claims_that_go_on_from_it,
};
pub use continuations::{
    f159_a_continuation_whose_answer_was_lost_and_is_sent_again_takes_effect_once,
    f161_a_continuation_a_transition_does_not_take_is_invalid_or_stale,
};
pub use deadline_pending::{
    f299_at_the_call_deadline_the_pending_end_of_another_attempt_that_is_no_result_becomes_deadline_exceeded,
    f300_at_the_call_deadline_the_pending_end_of_another_attempt_that_is_a_produced_result_stays,
    f301_one_microsecond_before_the_call_deadline_the_end_of_the_stopping_attempt_completes_the_call_with_the_end_of_another_attempt,
    f302_a_cancel_at_or_after_the_call_deadline_leaves_the_pending_end_of_another_attempt_as_the_deadline_decides,
    f303_a_result_the_stopping_attempt_produces_after_the_call_deadline_wins_over_the_end_of_another_attempt,
    f308_a_cancel_before_the_call_deadline_keeps_the_pending_end_of_another_attempt_and_the_deadline_applied_after_it_decides,
    f309_a_cancel_one_microsecond_before_the_call_deadline_leaves_the_end_of_the_stopping_attempt_to_complete_the_call_with_the_end_of_another_attempt,
};
pub use dispatch_span_ids::{
    f264_a_first_dispatch_gives_its_attempt_the_id_it_carried_into_a_group_queue_and_the_unassigned_queue,
    f265_a_retry_and_every_redelivery_of_a_unicast_call_give_their_attempts_the_id_their_own_dispatch_carried,
    f266_each_branch_of_a_broadcast_and_each_retry_or_redelivery_of_a_branch_has_the_id_its_own_dispatch_carried,
    f267_an_attempt_that_ends_unclaimed_is_read_with_the_id_of_its_dispatch,
    f268_a_dispatch_sent_again_is_stale_and_changes_nothing_the_id_included,
    f269_a_redelivery_sent_again_is_stale_and_makes_no_attempt_and_changes_nothing_the_id_included,
    f281_a_retry_dispatched_while_the_attempt_it_stopped_still_stops_has_an_id_of_its_own,
};
pub use expiry_claims::{
    f288_a_reaper_claim_whose_answer_was_lost_and_is_sent_again_returns_the_same_entries,
    f289_a_repeated_claim_returns_its_entries_and_leaves_the_hold_where_the_first_claim_put_it,
    f290_a_claim_sent_again_after_its_hold_lapsed_claims_the_due_entries_afresh,
    f291_a_claim_sent_again_does_not_return_entries_another_claim_took_after_its_hold_lapsed,
    f292_a_claim_id_sent_again_with_another_batch_or_ttl_is_invalid_and_writes_nothing,
    f293_a_released_claim_makes_its_entries_due_for_another_reaper_at_once,
    f294_releasing_a_claim_that_is_unknown_released_or_replayed_changes_nothing,
    f295_a_claim_partly_acknowledged_returns_and_releases_only_what_is_left,
    f296_claims_of_one_id_in_two_kinds_are_two_claims,
    f297_fifty_parallel_reapers_claiming_by_id_return_every_due_entry_exactly_once,
    f298_an_entry_its_transition_removed_after_the_claim_is_neither_returned_nor_brought_back,
    f304_an_entry_moved_back_to_due_and_claimed_by_another_claim_in_the_same_instant_is_that_claims_alone,
    f305_a_claim_whose_hold_lapsed_neither_releases_nor_repeats_the_entries_of_the_repeatable_claim_that_took_them,
    f306_an_entry_moved_after_the_claim_is_neither_returned_by_a_repeat_nor_made_due_by_a_release,
    f307_a_claim_repeated_one_microsecond_before_its_hold_ends_leaves_the_entries_due_for_another_claim_at_that_instant,
    f333_an_acknowledgement_by_a_claim_whose_hold_lapsed_leaves_the_entry_another_claim_took,
};
pub use forwarded_token::{
    f347_a_call_stored_with_a_forwarded_token_hands_it_to_its_claim_and_its_record_and_a_call_without_one_hands_none,
    f348_a_call_holds_its_token_while_it_waits_backs_off_or_is_redelivered,
    f349_a_forwarded_token_is_deleted_when_a_result_completes_the_call,
    f350_a_forwarded_token_is_deleted_when_a_cancel_ends_the_call_at_once_or_the_responder_acknowledges_it,
    f351_a_forwarded_token_is_deleted_when_a_resolution_ends_the_call,
    f354_an_ended_call_stays_without_its_token_when_its_admission_its_result_or_its_ending_is_sent_again,
    f355_a_claim_sent_again_hands_out_the_token_while_its_call_runs_and_none_once_the_call_ended,
    f357_an_admission_that_attached_to_a_held_dedup_record_or_conflicted_with_it_stores_no_call_and_is_answered_the_same_when_sent_again,
};
pub use invocation_fields::{
    f206_an_invocation_carries_the_declared_errors_progress_interval_and_tenant_of_its_call,
    f207_an_invocation_of_a_call_without_them_carries_none_of_them,
    f208_an_invocation_carries_the_deadline_of_its_attempt_from_its_own_claim,
};
pub use retrying::{
    f29_a_claim_by_the_avoided_session_skips_the_invocation_for_one_second,
    f37_a_retry_ends_the_attempt_and_the_call_waits_in_backoff_until_one_reaper_dispatches_the_next,
    f38_a_redelivery_returns_the_call_to_the_queue_of_its_group_as_the_next_attempt,
    f75_a_queued_invocation_is_deleted_when_its_call_becomes_terminal,
    f84_a_pre_claim_no_responders_or_overloaded_with_a_retry_goes_to_backoff,
    f85_a_retry_due_with_no_usable_group_retries_again_or_ends_the_call,
    f90_a_redelivered_invocation_stays_claimable_until_the_deadline,
    f104_redeliveries_do_not_consume_max_attempts,
    f210_an_acknowledgement_leaves_a_retry_entry_a_later_backoff_created_after_its_claim,
    f211_a_dispatch_from_backoff_is_stale_until_the_retry_is_due,
    f212_a_dispatch_at_or_after_the_deadline_is_stale,
};
pub use span_ids::{
    f252_a_call_keeps_the_span_id_its_admission_was_given_in_every_state,
    f253_an_admission_that_replays_or_joins_a_call_leaves_the_span_id_stored_first,
    f255_a_claim_of_several_invocations_gives_each_the_span_id_of_its_own_dispatch,
    f256_a_claim_sent_again_returns_the_attempts_and_span_ids_of_its_first_send,
    f259_fifty_parallel_claimers_leave_every_attempt_the_id_of_its_own_dispatch,
};
pub use stale_continuations::f190_a_continuation_decided_on_a_stale_read_ends_the_attempt_alone;
pub use streams::{
    f9_a_node_whose_lease_ended_has_its_streaming_calls_interrupted_through_the_set_and_the_resolve,
    f50_append_numbers_the_items_of_each_direction_from_1_contiguously,
    f51_an_append_sent_again_is_a_duplicate_that_adds_no_entry_and_no_activity,
    f52_a_seq_that_is_neither_the_next_nor_a_duplicate_is_a_conflict_that_writes_nothing,
    f53_credits_in_items_and_bytes_are_enforced_by_append_and_a_refused_append_writes_nothing,
    f54_a_grant_never_lowers_either_cumulative_value,
    f55_read_returns_the_items_from_a_seq_up_to_max_in_order,
    f56_an_end_marker_takes_the_next_seq_needs_no_credit_and_closes_its_channel,
    f57_every_append_that_writes_moves_the_stream_idle_entry_of_its_call,
    f58_an_append_to_a_call_that_ended_is_closed_and_what_was_appended_stays_readable,
    f62_sweep_of_streams_removes_only_the_channels_of_calls_that_ended_a_minute_ago,
    f64_stream_activity_is_published_for_each_direction_on_the_channel_of_its_call,
    f82_a_grant_is_published_and_stream_state_reflects_it_at_once,
    f94_the_streaming_calls_of_a_node_are_those_whose_caller_or_attempt_it_holds_until_they_end,
    f334_the_stream_methods_refuse_a_call_they_cannot_serve_and_a_read_of_nothing,
    f335_a_stream_idle_resolve_stops_the_attempt_of_a_running_call_with_idle_timeout_pending,
    f336_a_stream_idle_resolve_is_stale_unless_the_idle_entry_is_the_one_that_came_due,
    f337_a_stream_idle_resolve_leaves_a_call_nobody_claimed_alone,
    f338_a_stream_interrupted_resolve_stops_the_attempt_of_a_running_call_and_is_applied_once,
    f339_a_stream_interrupted_resolve_completes_a_call_nobody_claimed_and_is_stale_for_a_call_that_is_not_there,
    f340_the_stream_resolves_refuse_a_target_a_continuation_and_a_call_they_do_not_end,
    f341_a_claimed_streaming_call_that_takes_no_item_has_its_stream_idle_entry_due_an_idle_timeout_after_the_claim,
    f342_a_stream_violated_resolve_stops_the_attempt_of_a_running_call_with_the_outcome_the_core_decided_pending,
    f343_a_stream_violated_resolve_completes_a_call_nobody_claimed_and_is_stale_for_a_call_that_ended_or_is_not_there,
    f344_the_stream_violated_resolve_refuses_a_target_a_continuation_an_outcome_and_a_call_it_does_not_end,
    f345_an_item_appended_before_the_claim_arms_no_idle_entry_and_the_claim_arms_it_from_the_claim,
    f346_a_channel_whose_reader_is_slow_holds_no_more_entries_than_the_window_the_reader_granted,
    f352_a_forwarded_token_is_deleted_when_a_stream_resolution_ends_the_call,
};
pub use superseding::{
    f35_a_late_completion_of_an_older_attempt_wins_if_it_is_first,
    f77_a_non_current_attempts_failure_cancel_or_retryable_error_does_not_end_the_call,
    f87_a_non_current_stopping_attempt_answers_cancel_requested_can_win_and_ends_only_itself,
    f88_a_cancel_or_the_deadline_while_the_next_attempt_waits_leaves_the_call_running_until_the_stopping_attempt_ends,
    f96_two_stopping_attempts_at_the_deadline_complete_the_call_when_the_last_ends,
    f97_a_stopping_attempt_stays_live_and_non_current_while_the_next_attempt_waits_in_backoff,
    f101_a_non_winning_end_of_the_next_attempt_waits_for_the_stopping_one_which_can_still_win,
    f160_a_call_in_backoff_or_with_a_live_stopping_attempt_holds_its_slot_and_keeps_its_record_in_flight,
    f162_a_pre_claim_failure_of_a_call_in_backoff_retries_again_or_waits_for_the_stopping_attempt,
    f163_a_continuation_time_beyond_the_backend_time_range_is_invalid_and_changes_nothing,
    f217_a_cancel_of_a_call_that_holds_the_end_of_another_attempt_as_pending_records_the_cancel_and_keeps_that_outcome,
};
pub use unclaimed_failures::{
    f191_two_failures_of_one_unclaimed_attempt_apply_once,
    f192_a_failure_at_or_after_the_deadline_is_stale,
    f193_a_failure_of_an_attempt_that_is_not_the_current_one_is_stale,
    f194_a_failure_of_a_call_with_no_unclaimed_attempt_is_stale,
    f197_a_failure_of_a_waiting_call_is_stale_until_its_wait_has_ended,
    f198_a_failure_of_an_unclaimed_attempt_is_stale_for_a_call_in_any_other_state,
    f203_an_undispatched_broadcast_backs_off_for_a_retry_that_dispatches_it_again,
    f205_the_retries_a_broadcast_spent_finding_a_group_count_against_every_branch,
    f213_two_failures_of_one_unclaimed_attempt_of_a_branch_apply_once,
    f214_a_failure_of_a_branch_with_a_queued_or_claimed_attempt_is_stale,
    f215_a_failure_of_a_branch_at_or_after_the_deadline_is_stale,
    f216_a_branch_names_the_group_whose_queue_holds_its_invocation_until_it_is_claimed_or_expires,
    f331_a_failure_of_an_unclaimed_attempt_that_backs_off_is_stale_until_the_retry_is_due,
};

use crate::types::Retention;
use crate::{BackendError, BoxError, ManualClockError};

/// What every Backend the factory creates must keep, so the tests know when a record is past its retention.
pub const CONFORMANCE_RETENTION: Retention = Retention {
    audit: Duration::from_secs(3_600),
    revisions: NonZeroU32::MIN.saturating_add(2),
    revision_age: Duration::from_secs(7_200),
};

/// Why a conformance test failed other than by a failed assertion.
#[derive(Debug, thiserror::Error)]
pub enum ConformanceError {
    #[error("the backend factory failed")]
    Factory {
        #[source]
        source: BoxError,
    },
    #[error(transparent)]
    Backend(#[from] BackendError),
    #[error(transparent)]
    Clock(#[from] ManualClockError),
    #[error("no notification arrived within {waited:?}")]
    NoEvent { waited: Duration },
    #[error("the subscription ended")]
    SubscriptionEnded,
    /// A step that sets up a conformance scenario did not get what the scenario needs.
    #[error("the scenario could not be set up: {what}")]
    Setup { what: &'static str },
}

/// Expands to one test per conformance catalogue entry, run against the Backends the given factory creates.
///
/// Invoke it once at the top level of an adapter's integration test, with an expression of a type implementing
/// [`BackendFactory`](crate::conformance::BackendFactory). The tests land in a module named `conformance`, so
/// `just conformance` selects them, and run on `tokio`, which the invoking crate must have as a dev-dependency
/// with the `rt` and `macros` features.
///
/// `run_conformance!(factory; f1_…, f2_…)` expands to the named catalogue tests only, for the harness's own
/// tests.
#[macro_export]
macro_rules! run_conformance {
    ($factory:expr) => {
        $crate::run_conformance!(
            $factory;
            f1_now_is_monotonic_non_decreasing,
            f70_appended_audit_events_are_listed_newest_first_with_every_field,
            f359_an_audit_listing_by_action_returns_only_that_action,
            f360_an_audit_listing_since_a_time_includes_that_time_and_nothing_before,
            f361_an_audit_cursor_holds_across_an_append_and_the_last_page_has_no_next,
            f362_an_audit_cursor_that_was_not_handed_out_is_invalid,
            f363_an_audit_event_is_absent_once_its_retention_has_passed_without_a_sweep,
            f364_the_audit_sweep_deletes_only_expired_events_up_to_its_batch,
            f365_an_audit_append_deletes_what_retention_has_expired,
                    f367_an_audit_event_without_an_id_or_an_action_is_refused_and_nothing_is_kept,
            f369_audit_events_are_listed_in_the_order_they_were_appended_whatever_time_they_carry,
            f370_an_audit_event_dated_beyond_the_bound_past_backend_time_is_refused,
            f371_an_audit_listing_examines_a_bounded_number_of_entries_and_hands_out_a_cursor_to_go_on,
            f374_an_audit_event_dated_past_backend_time_is_kept_until_its_own_time_has_passed_retention,
            f375_an_audit_listing_does_not_examine_entries_appended_before_the_oldest_it_could_return,
            f376_a_revision_within_the_retained_count_is_kept_whatever_its_age,
            f377_a_revision_beyond_the_count_is_kept_until_the_bound_has_passed_since_it_stopped_being_the_latest,
            f378_the_latest_revision_is_never_swept_however_old,
            f379_the_revisions_of_two_contracts_are_swept_independently,
            f380_a_revision_sweep_deletes_the_oldest_up_to_its_batch_and_a_second_finds_nothing_more,
            f381_a_revision_sweep_leaves_the_contracts_sequence_and_the_revision_numbers_as_they_were,
            f2_put_revision_first_write_is_revision_1_at_seq_1,
            f3_put_revision_with_the_latest_content_hash_is_unchanged,
            f4_put_revision_with_a_stale_expect_seq_is_a_seq_mismatch,
            f5_contracts_since_returns_the_latest_state_of_contracts_changed_after_it,
            f6_delete_contract_removes_its_revisions_and_reports_it_deleted,
            f7_revisions_lists_a_contract_history_oldest_first,
            f8_concurrent_pushes_at_the_same_seq_write_exactly_one,
            f9_node_heartbeat_keeps_a_node_listed_until_its_node_lease_expires,
            f10_register_is_idempotent_by_reg_id,
            f11_registering_again_rebinds_the_registration_to_its_new_session_and_node,
            f12_renew_extends_the_lease_of_live_registrations,
            f13_an_expired_registration_is_absent_from_members_without_a_sweep,
            f14_deregister_removes_the_registration,
            f15_membership_changes_are_published_on_the_membership_channel,
            f16_advertised_credits_are_reflected_in_members_and_registrations,
            f17_admit_creates_an_admitted_call_with_its_dispatch_and_call_deadline_entries,
            f25_dispatch_queues_the_call_and_publishes_enqueued,
            f26_claim_returns_at_most_max_invocations_oldest_first,
            f27_claim_takes_from_every_op_of_the_registration_in_turn,
            f31_an_unclaimed_invocation_expires_into_a_claimable_queue_entry,
            f32_two_claimers_never_get_the_same_invocation,
            f33_claim_creates_the_attempt_lease_attempt_timeout_and_progress_entries,
            f34_the_first_result_of_an_attempt_wins,
            f36_a_result_after_the_final_one_is_already_completed,
            f39_every_final_end_of_a_running_call_releases_its_expiry_entries,
            f40_a_resolution_whose_target_has_moved_on_is_stale,
            f43_progress_renews_the_attempt_lease_and_rehomes_the_attempt,
            f200_only_the_session_that_holds_the_registration_an_attempt_was_claimed_through_may_renew_or_rehome_it,
            f202_a_session_whose_registration_lease_lapsed_no_longer_holds_an_attempt_claimed_through_it,
            f220_a_client_that_registers_the_lapsed_reg_id_of_another_does_not_hold_the_attempts_claimed_through_it,
            f221_a_client_that_registers_the_deregistered_reg_id_of_another_does_not_hold_the_attempts_claimed_through_it,
            f222_the_client_that_owns_a_lapsed_reg_id_registers_it_again_and_holds_its_attempts,
            f44_progress_of_an_ended_attempt_is_gone,
            f45_cancelling_an_unclaimed_call_completes_it_cancelled_without_executing,
            f46_cancelling_a_running_call_stops_its_attempt_and_tells_the_attempts_node,
            f47_cancelling_a_finished_call_changes_nothing_and_returns_its_outcome,
            f59_a_claimed_expiry_entry_is_hidden_for_its_claim_ttl_and_reappears_unless_acked,
            f60_parallel_reapers_never_both_transition_an_expired_entry,
            f61_ack_expired_removes_entries_without_acting_on_their_subjects,
            f62_sweep_removes_only_expired_records_of_its_kind,
            f63_every_record_is_absent_once_expired_without_a_sweep,
            f64_every_documented_event_is_published,
            f65_a_call_completes_end_to_end_by_polling_with_notifications_dropped,
            f66_methods_retried_after_the_backend_was_unavailable_take_effect_once,
            f67_a_claim_whose_node_died_before_sending_it_ends_by_the_attempt_lease,
            f68_duplicated_method_invocations_have_no_double_effect,
            f72_admit_replayed_by_call_id_returns_the_same_admission,
            f73_the_dispatch_watchdog_dispatches_a_call_its_admitting_node_left_admitted,
            f74_call_deadline_completes_an_admitted_call_with_deadline_exceeded,
            f76_claim_never_hands_out_an_invocation_of_a_terminal_call,
            f78_a_stopping_attempt_ends_by_its_result_a_cancel_ack_its_lease_or_its_stop_grace,
            f80_claim_invocations_replayed_by_claim_id_returns_the_same_invocations,
            f81_complete_replayed_exactly_returns_the_original_completion,
            f89_an_ignored_cancel_ends_at_the_stop_grace_when_configured_and_never_otherwise,
            f99_a_queue_expiry_at_the_deadline_defers_to_deadline_handling,
            f102_the_first_pending_outcome_wins_except_that_a_cancel_replaces_a_timeout,
            f103_a_queue_expiry_handled_after_the_deadline_defers_to_deadline_handling,
            f105_only_progress_reports_rearm_the_progress_entry,
            f106_deleting_a_deleted_contract_is_unchanged_and_an_unknown_one_is_invalid,
            f107_a_contract_pushed_after_its_deletion_continues_its_revision_numbers,
            f108_node_leave_removes_the_node_and_makes_its_node_lease_due_now,
            f109_leases_a_backend_cannot_represent_are_rejected,
            f110_registering_a_live_reg_id_with_another_group_or_ops_is_a_conflict,
            f372_a_registrations_listing_filtered_by_node_lists_that_nodes_registrations_only,
            f373_a_registration_keeps_the_sdk_its_session_declared,
            f111_contract_changes_are_published_on_the_contracts_channel,
            f112_registrations_lists_live_registrations_by_filter_in_pages,
            f113_register_rejects_a_registration_without_ops_or_with_a_repeated_op,
            f114_migrate_sets_the_layout_version_idempotently,
            f115_admit_rejects_a_call_its_record_contradicts_or_a_reused_call_id,
            f116_dispatch_is_precondition_checked_and_rejects_targets_the_call_cannot_take,
            f117_claim_takes_only_for_the_claimers_live_registration_and_rejects_bad_requests,
            f118_a_claimed_invocation_carries_the_call_and_records_its_attempt_running,
            f119_a_non_winning_result_of_the_current_attempt_ends_the_call_as_next_decides,
            f120_an_attempt_or_progress_timeout_without_retry_stops_the_attempt_with_a_pending_outcome,
            f121_the_deadline_of_a_running_call_stops_its_attempt_with_deadline_exceeded_pending,
            f122_a_failure_the_core_decides_completes_the_call_or_ends_the_attempt,
            f123_progress_rejects_an_unusable_lease_and_never_rearms_a_stopping_attempt,
            f124_cancel_rejects_a_long_reason_and_keeps_the_first_cancel_of_a_running_call,
            f218_a_cancel_at_or_after_the_call_deadline_leaves_deadline_exceeded_where_a_timer_had_stopped_the_attempt,
            f219_a_cancel_before_the_call_deadline_replaces_a_timers_pending_outcome_and_the_deadline_then_keeps_it,
            f225_the_end_of_an_attempt_a_timer_stopped_at_or_after_the_call_deadline_completes_the_call_deadline_exceeded_before_the_reaper_ran,
            f226_the_end_of_an_attempt_a_timer_stopped_before_the_call_deadline_keeps_the_timers_outcome_and_a_winning_result_after_it_wins,
            f227_a_cancel_at_or_after_the_call_deadline_of_a_call_with_no_pending_outcome_ends_it_cancelled,
            f125_a_declared_error_is_returned_readable_and_a_malformed_one_is_refused,
            f126_a_queue_expiry_completes_the_queued_call_with_the_cores_outcome,
            f127_a_completed_call_keeps_its_result_for_its_result_retention,
            f128_notify_publishes_on_its_channel_and_unsubscribe_stops_delivery,
            f204_a_dropped_subscription_leaves_the_other_subscriptions_of_its_channels_delivering,
            f129_calls_lists_the_calls_matching_every_field_of_its_filter_by_call_id,
            f130_a_non_terminal_listing_of_one_finds_a_live_call_of_the_op_among_completed_ones,
            f131_calls_pages_by_cursor_and_rejects_a_cursor_it_did_not_hand_out,
            f132_admit_says_whether_it_made_the_call_or_replayed_its_admission,
            f133_dispatch_reports_the_call_moving_from_admitted_to_queued,
            f134_complete_reports_the_attempt_and_call_it_ended_and_a_replay_reports_none,
            f135_resolve_reports_what_each_reason_ended_or_stopped,
            f136_cancel_reports_what_it_stopped_or_finished_and_a_repeat_reports_a_replay,
            f245_a_move_names_the_op_pattern_and_admission_of_its_call_and_the_op_and_group_of_its_attempts,
            f246_a_move_of_a_broadcast_names_the_group_of_the_branch_whose_attempt_it_names,
            f250_a_move_says_whether_the_end_of_an_attempt_led_to_a_retry_or_a_redelivery,
            f251_a_move_of_a_broadcast_branch_says_what_the_end_of_its_attempt_led_to,
            f382_a_move_says_whether_the_trace_of_its_call_is_sampled,
            f383_the_record_says_whether_the_end_of_an_attempt_led_to_a_redelivery,
            f384_the_record_dates_each_retry_a_branch_scheduled_and_when_it_is_due,
            f385_a_result_that_wins_a_branch_names_the_live_attempts_of_the_branch_it_superseded,
            f386_the_record_dates_the_queueing_of_each_attempt_and_the_end_of_one_nobody_claimed,
            f387_the_record_keeps_the_user_attributes_the_spans_show_as_they_were_admitted,
            f388_the_sampler_lease_is_granted_when_free_and_never_taken_from_a_live_holder,
            f389_a_holder_that_acquires_again_renews_its_lease_from_now_for_the_ttl_it_names,
            f390_a_sampler_lease_passes_on_exactly_when_its_ttl_has_passed,
            f391_a_release_passes_the_lease_on_at_once_and_a_release_by_a_non_holder_changes_nothing,
            f392_nodes_racing_for_the_sampler_lease_get_exactly_one_holder,
            f393_a_sampler_ttl_the_backend_cannot_represent_is_invalid_and_changes_nothing,
            f394_the_counts_of_a_backend_that_holds_nothing_are_empty,
            f395_a_call_is_in_flight_from_its_admission_until_every_way_it_can_end,
            f396_a_call_whose_attempt_runs_stays_in_flight_until_its_result_or_the_loss_of_its_lease,
            f397_a_queue_holds_an_invocation_from_its_dispatch_until_a_claim_a_cancel_the_deadline_or_its_queue_expiry,
            f398_a_registration_counts_for_each_op_it_serves_until_it_ends_or_its_lease_has_passed,
            f399_a_registration_whose_lease_has_passed_is_not_counted_with_or_without_a_sweep,
            f400_a_broadcast_is_one_call_in_flight_and_one_invocation_in_the_queue_of_each_branch,
            f137_a_registration_records_its_owning_client_and_only_that_client_may_rebind_it,
            f22_dedup_admits_a_new_call_attaches_an_equal_request_and_conflicts_with_another,
            f24_an_expired_dedup_record_is_treated_absent,
            f49_the_deadline_of_a_running_call_keeps_the_dedup_record_in_flight_until_it_stops,
            f79_an_attempt_timeout_keeps_the_dedup_record_in_flight_until_the_stop_completes,
            f138_a_final_outcome_keeps_or_releases_the_dedup_record_by_its_code,
            f139_a_completed_idempotent_call_keeps_its_result_until_its_record_expires,
            f140_an_admit_sent_again_with_the_same_call_id_replays_its_dedup_answer,
            f141_parallel_admits_of_one_key_make_exactly_one_call,
            f142_admit_rejects_a_dedup_claim_its_record_does_not_back,
            f143_dedup_record_reads_the_record_of_an_op_scope_and_key_and_sweep_deletes_the_expired,
            f144_a_lost_answer_and_a_duplicated_admit_make_one_call,
            f145_a_completed_record_attaches_with_its_cached_flag_by_the_size_of_the_result,
            f18_a_rate_quota_admits_exactly_its_burst_under_50_parallel_admits,
            f19_a_concurrency_slot_is_released_when_its_call_is_terminal,
            f20_a_concurrency_slot_of_a_missing_or_terminal_call_is_pruned_and_never_released_by_time,
            f21_a_throttled_admit_writes_nothing_and_a_later_refusal_leaves_the_earlier_quotas_unconsumed,
            f23_a_dedup_attach_consumes_rate_and_not_concurrency,
            f199_a_keyed_call_refused_by_a_full_concurrency_key_writes_no_call_no_record_and_no_answer,
            f146_a_rate_quota_follows_gcra_exactly_at_the_burst_and_the_steady_rate,
            f147_admit_rejects_quota_terms_it_cannot_enforce,
            f148_a_lost_answer_never_consumes_a_quota_twice,
            f149_sweep_deletes_the_rate_state_that_cannot_throttle_any_more,
            f100_a_waiting_call_whose_node_died_is_dispatched_by_a_reaper_once_a_responder_appears,
            f150_wait_moves_an_admitted_call_to_waiting_and_reschedules_a_waiting_one,
            f151_a_responder_that_appears_takes_the_waiting_call_exactly_once,
            f152_a_wait_expires_at_its_end_by_backend_time_and_exactly_one_reaper_ends_it,
            f153_the_deadline_cancel_and_failure_outrank_the_wait_and_remove_its_entry,
            f154_an_invocation_queued_for_a_responder_to_appear_expires_at_the_end_of_the_wait,
            f155_a_waiting_call_holds_its_concurrency_slot_until_it_ends,
            f156_a_waiting_call_keeps_its_dedup_record_in_flight_until_it_ends,
            f157_a_wait_whose_answer_was_lost_reports_a_replay_and_one_not_executed_changes_nothing,
            f158_a_dispatch_or_claim_of_a_waiting_call_whose_answer_was_lost_takes_effect_once,
            f42_a_result_over_the_cache_limit_is_not_cached_but_the_call_keeps_it_for_its_retention,
            f93_a_dedup_attach_takes_no_concurrency_slot_and_the_slot_of_a_terminal_call_is_pruned,
            f98_a_replayed_admit_consumes_no_rate_and_a_throttled_admit_is_not_cached,
            f159_a_continuation_whose_answer_was_lost_and_is_sent_again_takes_effect_once,
            f161_a_continuation_a_transition_does_not_take_is_invalid_or_stale,
            f162_a_pre_claim_failure_of_a_call_in_backoff_retries_again_or_waits_for_the_stopping_attempt,
            f163_a_continuation_time_beyond_the_backend_time_range_is_invalid_and_changes_nothing,
            f37_a_retry_ends_the_attempt_and_the_call_waits_in_backoff_until_one_reaper_dispatches_the_next,
            f84_a_pre_claim_no_responders_or_overloaded_with_a_retry_goes_to_backoff,
            f85_a_retry_due_with_no_usable_group_retries_again_or_ends_the_call,
            f38_a_redelivery_returns_the_call_to_the_queue_of_its_group_as_the_next_attempt,
            f90_a_redelivered_invocation_stays_claimable_until_the_deadline,
            f104_redeliveries_do_not_consume_max_attempts,
            f75_a_queued_invocation_is_deleted_when_its_call_becomes_terminal,
            f29_a_claim_by_the_avoided_session_skips_the_invocation_for_one_second,
            f97_a_stopping_attempt_stays_live_and_non_current_while_the_next_attempt_waits_in_backoff,
            f35_a_late_completion_of_an_older_attempt_wins_if_it_is_first,
            f77_a_non_current_attempts_failure_cancel_or_retryable_error_does_not_end_the_call,
            f87_a_non_current_stopping_attempt_answers_cancel_requested_can_win_and_ends_only_itself,
            f88_a_cancel_or_the_deadline_while_the_next_attempt_waits_leaves_the_call_running_until_the_stopping_attempt_ends,
            f96_two_stopping_attempts_at_the_deadline_complete_the_call_when_the_last_ends,
            f217_a_cancel_of_a_call_that_holds_the_end_of_another_attempt_as_pending_records_the_cancel_and_keeps_that_outcome,
            f101_a_non_winning_end_of_the_next_attempt_waits_for_the_stopping_one_which_can_still_win,
            f160_a_call_in_backoff_or_with_a_live_stopping_attempt_holds_its_slot_and_keeps_its_record_in_flight,
            f28_group_max_in_flight_is_enforced_exactly_across_parallel_claimers,
            f201_members_reports_how_many_attempts_of_the_op_run_in_each_group,
            f30_the_unassigned_queue_is_claimable_by_any_group_once,
            f71_the_group_in_flight_set_returns_to_what_runs_after_every_end_of_an_attempt,
            f91_two_ops_of_one_registration_are_limited_each_by_its_own_limit,
            f164_an_unassigned_invocation_with_allowed_groups_is_claimable_by_those_groups_only,
            f165_an_unassigned_invocation_expires_ends_with_its_call_and_avoids_a_session_like_a_group_queue,
            f166_a_group_claims_from_the_unassigned_queue_up_to_its_own_limit,
            f167_admit_rejects_a_group_limit_it_cannot_enforce,
            f168_a_claim_sent_again_holds_one_place_and_an_end_executed_twice_frees_one,
            f169_an_attempt_whose_lease_has_passed_does_not_count_and_a_renewed_lease_does,
            f170_a_time_beyond_the_backend_time_range_is_invalid_and_writes_nothing,
            f171_the_next_attempt_ending_without_winning_while_an_older_one_stops_keeps_every_place_truthful,
            f41_a_broadcast_collects_by_all_first_ok_and_quorum_with_their_early_exits,
            f95_at_the_deadline_a_broadcast_is_incomplete_with_its_branches_never_a_bare_deadline_exceeded,
            f172_a_broadcast_dispatch_makes_one_branch_per_group_each_claimed_in_its_own_group,
            f173_a_branch_retries_redelivers_and_stops_alone,
            f174_the_decided_outcome_stands_while_the_rest_of_the_branches_end,
            f175_a_cancel_decides_a_broadcast_cancelled_with_its_branches,
            f176_dispatch_rejects_the_targets_a_broadcast_cannot_take,
            f177_a_collect_decision_or_dispatch_sent_again_or_raced_takes_effect_once,
            f178_a_broadcast_holds_one_slot_and_one_dedup_record_until_the_call_ends,
            f179_a_broadcast_caches_the_decided_results_together_against_the_size_limit,
            f83_a_broadcast_waits_backend_driven_and_a_reaper_dispatches_it_when_members_appear,
            f92_a_waiting_broadcast_is_rescheduled_from_waiting_to_waiting_and_ends_without_responders,
            f180_a_branch_still_running_when_the_collect_is_decided_is_decided_as_unknown_with_its_attempt,
            f181_an_incomplete_broadcast_completes_its_dedup_record_when_its_last_branch_ends,
            f223_a_broadcast_failed_incomplete_before_its_dispatch_ends_incomplete_with_no_branch_and_keeps_its_key,
            f224_a_broadcast_whose_deadline_comes_before_its_dispatch_ends_incomplete_with_no_branch,
            f228_the_deadline_makes_the_branch_of_a_broadcast_a_timer_stopped_deadline_exceeded,
            f229_a_cancel_before_the_deadline_replaces_the_pending_outcome_a_timer_set_on_a_branch,
            f230_a_cancel_at_or_after_the_deadline_leaves_a_branch_a_timer_stopped_deadline_exceeded,
            f231_a_waiting_broadcast_failed_incomplete_ends_at_once_where_any_other_failure_waits_for_the_end_of_the_wait,
            f232_the_results_of_the_branches_that_ended_are_readable_while_the_broadcast_runs_in_the_order_of_the_dispatch,
            f233_a_branch_that_retried_is_read_once_with_its_final_outcome_and_not_while_it_backs_off,
            f234_once_the_collect_is_decided_the_read_is_the_decided_snapshot_which_a_late_result_does_not_change,
            f235_a_call_that_is_not_a_dispatched_broadcast_has_no_ended_branch_and_an_unknown_call_has_no_record,
            f236_a_response_over_the_cached_result_limit_is_read_whole_and_a_branch_end_announces_itself_on_the_call_channel,
            f237_the_step_that_decides_a_broadcast_announces_the_call_once_whether_or_not_a_branch_ended,
            f238_a_branch_read_before_the_decision_has_the_outcome_and_the_response_the_decision_and_the_stored_result_carry,
            f239_the_progress_a_broadcast_records_is_the_latest_report_of_any_of_its_branches,
            f240_a_branch_that_retries_keeps_the_report_it_made_until_its_new_attempt_reports,
            f241_a_stopping_attempt_and_a_branch_the_decision_stopped_still_report_and_an_ended_attempt_does_not,
            f243_one_progress_call_announces_a_call_once_however_many_of_its_branches_reported,
            f244_the_events_of_a_channel_arrive_in_the_order_their_publishing_calls_returned,
            f242_the_groups_a_reader_already_has_are_not_read_again_and_the_rest_keep_their_order,
            f48_cancel_by_key_cancels_the_call_its_record_names_within_its_scope,
            f182_a_cancel_by_key_executed_twice_or_whose_answer_was_lost_takes_effect_once,
            f183_every_cause_that_stops_an_attempt_tells_the_node_holding_it_its_reason,
            f184_a_subscriber_that_missed_the_event_still_learns_the_reason_from_its_heartbeat,
            f185_the_events_of_one_attempt_arrive_in_the_order_its_reasons_came,
            f186_a_retry_and_a_redelivery_publish_each_state_they_put_the_call_in,
            f187_an_attempt_stopped_for_a_retry_and_a_retry_before_a_claim_publish_their_changes,
            f188_waiting_and_the_unassigned_queue_publish_the_changes_they_make,
            f189_a_broadcast_publishes_its_dispatch_its_decision_and_the_cancel_of_its_branches,
            f190_a_continuation_decided_on_a_stale_read_ends_the_attempt_alone,
            f191_two_failures_of_one_unclaimed_attempt_apply_once,
            f192_a_failure_at_or_after_the_deadline_is_stale,
            f203_an_undispatched_broadcast_backs_off_for_a_retry_that_dispatches_it_again,
            f205_the_retries_a_broadcast_spent_finding_a_group_count_against_every_branch,
            f206_an_invocation_carries_the_declared_errors_progress_interval_and_tenant_of_its_call,
            f207_an_invocation_of_a_call_without_them_carries_none_of_them,
            f208_an_invocation_carries_the_deadline_of_its_attempt_from_its_own_claim,
            f209_an_acknowledgement_leaves_a_progress_entry_a_report_re_armed_after_its_claim,
            f210_an_acknowledgement_leaves_a_retry_entry_a_later_backoff_created_after_its_claim,
            f211_a_dispatch_from_backoff_is_stale_until_the_retry_is_due,
            f212_a_dispatch_at_or_after_the_deadline_is_stale,
            f213_two_failures_of_one_unclaimed_attempt_of_a_branch_apply_once,
            f214_a_failure_of_a_branch_with_a_queued_or_claimed_attempt_is_stale,
            f215_a_failure_of_a_branch_at_or_after_the_deadline_is_stale,
            f216_a_branch_names_the_group_whose_queue_holds_its_invocation_until_it_is_claimed_or_expires,
            f193_a_failure_of_an_attempt_that_is_not_the_current_one_is_stale,
            f194_a_failure_of_a_call_with_no_unclaimed_attempt_is_stale,
            f195_calls_lists_the_calls_waiting_for_the_responder_of_an_op_page_by_page,
            f368_calls_since_a_time_lists_the_calls_admitted_at_or_after_it_and_no_earlier_one,
            f196_a_duplicate_of_a_call_in_backoff_or_waiting_for_a_responder_attaches_and_starts_nothing,
            f197_a_failure_of_a_waiting_call_is_stale_until_its_wait_has_ended,
            f198_a_failure_of_an_unclaimed_attempt_is_stale_for_a_call_in_any_other_state,
            f252_a_call_keeps_the_span_id_its_admission_was_given_in_every_state,
            f253_an_admission_that_replays_or_joins_a_call_leaves_the_span_id_stored_first,
                    f255_a_claim_of_several_invocations_gives_each_the_span_id_of_its_own_dispatch,
            f256_a_claim_sent_again_returns_the_attempts_and_span_ids_of_its_first_send,
                            f259_fifty_parallel_claimers_leave_every_attempt_the_id_of_its_own_dispatch,
            f260_a_progress_report_is_stamped_with_the_time_the_backend_records_it_and_no_other,
            f261_two_reports_of_equal_content_are_two_reports_and_the_later_has_the_later_time,
            f262_a_progress_entry_sent_again_keeps_the_time_of_its_first_recording,
            f263_an_entry_delivered_twice_announces_and_stamps_once_and_a_report_of_an_ended_attempt_changes_nothing,
            f264_a_first_dispatch_gives_its_attempt_the_id_it_carried_into_a_group_queue_and_the_unassigned_queue,
            f265_a_retry_and_every_redelivery_of_a_unicast_call_give_their_attempts_the_id_their_own_dispatch_carried,
            f266_each_branch_of_a_broadcast_and_each_retry_or_redelivery_of_a_branch_has_the_id_its_own_dispatch_carried,
            f267_an_attempt_that_ends_unclaimed_is_read_with_the_id_of_its_dispatch,
            f268_a_dispatch_sent_again_is_stale_and_changes_nothing_the_id_included,
            f269_a_redelivery_sent_again_is_stale_and_makes_no_attempt_and_changes_nothing_the_id_included,
            f270_a_claim_that_passes_over_the_bound_or_fewer_ahead_of_an_invocation_takes_it_and_does_not_stop,
            f271_a_claim_stops_at_the_bound_and_the_next_one_goes_on_from_its_continuation,
            f272_a_claim_behind_many_times_the_bound_reaches_the_invocation_after_one_claim_per_bound,
            f273_every_invocation_that_waited_behind_the_limit_of_its_group_is_claimed_once_oldest_first,
            f274_the_bound_of_one_op_leaves_another_op_of_the_registration_its_turn,
            f275_a_claim_sent_again_returns_the_same_answer_with_its_continuation,
            f276_fifty_parallel_claimers_behind_more_than_the_bound_claim_every_invocation_once,
            f278_a_claim_that_filled_its_max_keeps_nothing_and_the_next_one_starts_at_the_head,
            f282_an_invocation_behind_passed_over_entries_is_reached_in_one_claim_per_bound,
            f283_a_claim_after_a_chain_starts_at_the_head_and_takes_what_a_freed_place_lets_in,
            f284_a_backlog_that_grows_never_lets_a_newer_invocation_pass_an_older_one_that_a_freed_place_admits,
            f285_a_claim_id_sent_again_with_another_continuation_or_none_is_a_reused_id,
            f286_a_continuation_of_another_registration_or_a_garbled_one_is_invalid_and_writes_nothing,
            f287_a_continuation_whose_entry_left_the_queue_goes_on_after_its_place_and_not_from_the_head,
            f310_a_continuation_that_names_an_op_the_registration_no_longer_serves_is_invalid_and_writes_nothing,
            f311_a_continuation_that_names_a_queue_of_another_group_than_the_registrations_is_invalid_and_writes_nothing,
            f312_a_continuation_of_the_registration_with_something_after_its_position_is_invalid_and_writes_nothing,
            f313_a_continuation_whose_entry_left_a_queue_of_entries_queued_at_distinct_times_goes_on_after_its_time,
            f314_a_continuation_whose_entry_left_a_queue_of_entries_queued_at_one_time_goes_on_after_it_among_them,
            f315_a_queue_a_claim_read_to_its_end_is_not_read_again_by_the_claims_that_go_on_from_it,
            f288_a_reaper_claim_whose_answer_was_lost_and_is_sent_again_returns_the_same_entries,
            f289_a_repeated_claim_returns_its_entries_and_leaves_the_hold_where_the_first_claim_put_it,
            f290_a_claim_sent_again_after_its_hold_lapsed_claims_the_due_entries_afresh,
            f291_a_claim_sent_again_does_not_return_entries_another_claim_took_after_its_hold_lapsed,
            f292_a_claim_id_sent_again_with_another_batch_or_ttl_is_invalid_and_writes_nothing,
            f293_a_released_claim_makes_its_entries_due_for_another_reaper_at_once,
            f294_releasing_a_claim_that_is_unknown_released_or_replayed_changes_nothing,
            f295_a_claim_partly_acknowledged_returns_and_releases_only_what_is_left,
            f296_claims_of_one_id_in_two_kinds_are_two_claims,
            f297_fifty_parallel_reapers_claiming_by_id_return_every_due_entry_exactly_once,
            f298_an_entry_its_transition_removed_after_the_claim_is_neither_returned_nor_brought_back,
            f299_at_the_call_deadline_the_pending_end_of_another_attempt_that_is_no_result_becomes_deadline_exceeded,
            f300_at_the_call_deadline_the_pending_end_of_another_attempt_that_is_a_produced_result_stays,
            f301_one_microsecond_before_the_call_deadline_the_end_of_the_stopping_attempt_completes_the_call_with_the_end_of_another_attempt,
            f302_a_cancel_at_or_after_the_call_deadline_leaves_the_pending_end_of_another_attempt_as_the_deadline_decides,
            f303_a_result_the_stopping_attempt_produces_after_the_call_deadline_wins_over_the_end_of_another_attempt,
            f308_a_cancel_before_the_call_deadline_keeps_the_pending_end_of_another_attempt_and_the_deadline_applied_after_it_decides,
            f309_a_cancel_one_microsecond_before_the_call_deadline_leaves_the_end_of_the_stopping_attempt_to_complete_the_call_with_the_end_of_another_attempt,
            f316_at_the_call_deadline_the_pending_end_of_another_attempt_of_a_branch_that_is_no_result_becomes_deadline_exceeded,
            f317_at_the_call_deadline_the_pending_end_of_another_attempt_of_a_branch_that_is_a_produced_result_stays,
            f318_one_microsecond_before_the_call_deadline_the_end_of_the_stopping_attempt_ends_the_branch_with_the_end_of_another_attempt,
            f304_an_entry_moved_back_to_due_and_claimed_by_another_claim_in_the_same_instant_is_that_claims_alone,
            f305_a_claim_whose_hold_lapsed_neither_releases_nor_repeats_the_entries_of_the_repeatable_claim_that_took_them,
            f306_an_entry_moved_after_the_claim_is_neither_returned_by_a_repeat_nor_made_due_by_a_release,
            f307_a_claim_repeated_one_microsecond_before_its_hold_ends_leaves_the_entries_due_for_another_claim_at_that_instant,
            f279_a_report_id_of_one_attempt_is_a_new_report_on_the_next_attempt_of_the_branch,
            f280_the_branches_of_a_broadcast_that_report_with_one_id_make_two_reports,
            f281_a_retry_dispatched_while_the_attempt_it_stopped_still_stops_has_an_id_of_its_own,
            f319_a_reselected_invocation_leaves_the_queue_of_its_group_for_the_queue_of_another_whole,
            f320_a_reselection_is_stale_before_the_queue_expiry_at_the_deadline_after_a_claim_for_another_attempt_and_when_sent_again,
            f321_an_invocation_claimed_before_its_queue_expiry_is_not_reselected_and_one_reselected_before_it_cannot_be_claimed_from_its_old_group,
            f322_a_reselection_that_names_a_branch_the_same_or_no_group_queue_a_continuation_or_a_time_out_of_range_is_invalid_and_writes_nothing,
            f323_every_group_an_invocation_left_is_kept_in_order_and_a_new_attempt_starts_with_none,
            f324_a_reselection_moves_the_queue_entry_to_the_new_expiry_and_an_acknowledgement_of_the_old_one_leaves_it,
            f325_a_reselection_announces_the_invocation_to_the_group_it_entered,
            f326_twenty_reselections_of_one_invocation_apply_once,
            f327_a_claim_over_an_invocation_that_avoids_its_session_takes_nothing_and_says_it_passed_over,
            f328_a_claim_that_finds_nothing_for_anyone_says_it_passed_over_nothing,
            f329_a_claim_that_took_one_invocation_and_passed_over_another_says_both,
            f330_a_claim_sent_again_answers_what_the_first_answered_it_passed_over,
            f331_a_failure_of_an_unclaimed_attempt_that_backs_off_is_stale_until_the_retry_is_due,
            f332_an_acknowledgement_or_a_release_acts_on_an_entry_only_while_its_claim_is_the_holder_and_a_reselection_ends_that_hold,
            f333_an_acknowledgement_by_a_claim_whose_hold_lapsed_leaves_the_entry_another_claim_took,
            f50_append_numbers_the_items_of_each_direction_from_1_contiguously,
            f51_an_append_sent_again_is_a_duplicate_that_adds_no_entry_and_no_activity,
            f52_a_seq_that_is_neither_the_next_nor_a_duplicate_is_a_conflict_that_writes_nothing,
            f53_credits_in_items_and_bytes_are_enforced_by_append_and_a_refused_append_writes_nothing,
            f54_a_grant_never_lowers_either_cumulative_value,
            f55_read_returns_the_items_from_a_seq_up_to_max_in_order,
            f56_an_end_marker_takes_the_next_seq_needs_no_credit_and_closes_its_channel,
            f57_every_append_that_writes_moves_the_stream_idle_entry_of_its_call,
            f58_an_append_to_a_call_that_ended_is_closed_and_what_was_appended_stays_readable,
            f82_a_grant_is_published_and_stream_state_reflects_it_at_once,
            f334_the_stream_methods_refuse_a_call_they_cannot_serve_and_a_read_of_nothing,
            f9_a_node_whose_lease_ended_has_its_streaming_calls_interrupted_through_the_set_and_the_resolve,
            f335_a_stream_idle_resolve_stops_the_attempt_of_a_running_call_with_idle_timeout_pending,
            f336_a_stream_idle_resolve_is_stale_unless_the_idle_entry_is_the_one_that_came_due,
            f337_a_stream_idle_resolve_leaves_a_call_nobody_claimed_alone,
            f338_a_stream_interrupted_resolve_stops_the_attempt_of_a_running_call_and_is_applied_once,
            f339_a_stream_interrupted_resolve_completes_a_call_nobody_claimed_and_is_stale_for_a_call_that_is_not_there,
            f340_the_stream_resolves_refuse_a_target_a_continuation_and_a_call_they_do_not_end,
            f341_a_claimed_streaming_call_that_takes_no_item_has_its_stream_idle_entry_due_an_idle_timeout_after_the_claim,
            f342_a_stream_violated_resolve_stops_the_attempt_of_a_running_call_with_the_outcome_the_core_decided_pending,
            f343_a_stream_violated_resolve_completes_a_call_nobody_claimed_and_is_stale_for_a_call_that_ended_or_is_not_there,
            f344_the_stream_violated_resolve_refuses_a_target_a_continuation_an_outcome_and_a_call_it_does_not_end,
            f345_an_item_appended_before_the_claim_arms_no_idle_entry_and_the_claim_arms_it_from_the_claim,
            f346_a_channel_whose_reader_is_slow_holds_no_more_entries_than_the_window_the_reader_granted,
            f347_a_call_stored_with_a_forwarded_token_hands_it_to_its_claim_and_its_record_and_a_call_without_one_hands_none,
            f348_a_call_holds_its_token_while_it_waits_backs_off_or_is_redelivered,
            f349_a_forwarded_token_is_deleted_when_a_result_completes_the_call,
            f350_a_forwarded_token_is_deleted_when_a_cancel_ends_the_call_at_once_or_the_responder_acknowledges_it,
            f351_a_forwarded_token_is_deleted_when_a_resolution_ends_the_call,
            f352_a_forwarded_token_is_deleted_when_a_stream_resolution_ends_the_call,
            f353_a_broadcast_hands_its_token_to_every_branch_and_deletes_it_when_the_call_becomes_terminal,
            f354_an_ended_call_stays_without_its_token_when_its_admission_its_result_or_its_ending_is_sent_again,
            f355_a_claim_sent_again_hands_out_the_token_while_its_call_runs_and_none_once_the_call_ended,
            f356_a_claim_of_a_branch_sent_again_hands_out_the_token_while_the_broadcast_runs_and_none_once_it_ended,
            f357_an_admission_that_attached_to_a_held_dedup_record_or_conflicted_with_it_stores_no_call_and_is_answered_the_same_when_sent_again,
            f358_a_claim_of_a_branch_that_ended_hands_out_no_token_while_another_branch_still_runs,
            f94_the_streaming_calls_of_a_node_are_those_whose_caller_or_attempt_it_holds_until_they_end,
            f62_sweep_of_streams_removes_only_the_channels_of_calls_that_ended_a_minute_ago,
            f64_stream_activity_is_published_for_each_direction_on_the_channel_of_its_call,
        );
    };
    ($factory:expr; $($test:ident),+ $(,)?) => {
        fn conformance_factory() -> impl $crate::conformance::BackendFactory {
            $factory
        }

        mod conformance {
            $(
                #[::tokio::test]
                async fn $test() -> ::std::result::Result<(), $crate::conformance::ConformanceError> {
                    $crate::conformance::$test(&super::conformance_factory()).await
                }
            )+
        }
    };
}

#[cfg(test)]
#[path = "mod_test.rs"]
mod mod_test;
