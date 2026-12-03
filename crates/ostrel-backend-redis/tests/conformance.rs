//! Runs the Backend conformance suite against the Redis Backend, on Redis and on Valkey.

mod support;

use std::sync::Arc;

use ostrel_backend::conformance::BackendFactory;
use ostrel_backend::{BoxError, ManualClock};
use ostrel_backend_redis::RedisBackend;
use support::{RunningServer, Server};
use tokio::sync::Mutex;

/// Gives every conformance test a Backend on a server of its own, under a key prefix of its own.
///
/// nextest runs each test in its own process, so each test starts its own server, which lives as long as the
/// factory the suite holds for the whole test. The unique prefix keeps tests apart wherever tests share a
/// server (`cargo test` runs a file's tests in one process), and keeps the adapter honest about prefixing.
struct RedisFactory {
    server: Server,
    running: Mutex<Option<RunningServer>>,
}

impl RedisFactory {
    fn new(server: Server) -> Self {
        Self {
            server,
            running: Mutex::new(None),
        }
    }
}

impl BackendFactory for RedisFactory {
    type Backend = RedisBackend;

    async fn create(&self, clock: Arc<ManualClock>) -> Result<RedisBackend, BoxError> {
        let mut running = self.running.lock().await;
        if running.is_none() {
            *running = Some(self.server.start().await?);
        }
        let server = running.as_ref().ok_or("the server did not start")?;
        let key_prefix = format!("conformance-{}:", uuid::Uuid::now_v7());
        let backend =
            RedisBackend::connect_with_clock(server.settings(&key_prefix)?, clock).await?;
        Ok(backend)
    }
}

mod on_redis {
    ostrel_backend::run_conformance!(
        super::RedisFactory::new(super::Server::Redis);
        f1_now_is_monotonic_non_decreasing,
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
        f44_progress_of_an_ended_attempt_is_gone,
        f45_cancelling_an_unclaimed_call_completes_it_cancelled_without_executing,
        f46_cancelling_a_running_call_stops_its_attempt_and_tells_the_attempts_node,
        f47_cancelling_a_finished_call_changes_nothing_and_returns_its_outcome,
        f72_admit_replayed_by_call_id_returns_the_same_admission,
        f74_call_deadline_completes_an_admitted_call_with_deadline_exceeded,
        f76_claim_never_hands_out_an_invocation_of_a_terminal_call,
        f78_a_stopping_attempt_ends_by_its_result_a_cancel_ack_its_lease_or_its_stop_grace,
        f80_claim_invocations_replayed_by_claim_id_returns_the_same_invocations,
        f81_complete_replayed_exactly_returns_the_original_completion,
        f89_an_ignored_cancel_ends_at_the_stop_grace_when_configured_and_never_otherwise,
        f102_the_first_pending_outcome_wins_except_that_a_cancel_replaces_a_timeout,
        f105_only_progress_reports_rearm_the_progress_entry,
        f106_deleting_a_deleted_contract_is_unchanged_and_an_unknown_one_is_invalid,
        f107_a_contract_pushed_after_its_deletion_continues_its_revision_numbers,
        f108_node_leave_removes_the_node_and_makes_its_node_lease_due_now,
        f109_leases_a_backend_cannot_represent_are_rejected,
        f110_registering_a_live_reg_id_with_another_group_or_ops_is_a_conflict,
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
        f125_a_declared_error_is_returned_readable_and_a_malformed_one_is_refused,
    );
}

mod on_valkey {
    ostrel_backend::run_conformance!(
        super::RedisFactory::new(super::Server::Valkey);
        f1_now_is_monotonic_non_decreasing,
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
        f44_progress_of_an_ended_attempt_is_gone,
        f45_cancelling_an_unclaimed_call_completes_it_cancelled_without_executing,
        f46_cancelling_a_running_call_stops_its_attempt_and_tells_the_attempts_node,
        f47_cancelling_a_finished_call_changes_nothing_and_returns_its_outcome,
        f72_admit_replayed_by_call_id_returns_the_same_admission,
        f74_call_deadline_completes_an_admitted_call_with_deadline_exceeded,
        f76_claim_never_hands_out_an_invocation_of_a_terminal_call,
        f78_a_stopping_attempt_ends_by_its_result_a_cancel_ack_its_lease_or_its_stop_grace,
        f80_claim_invocations_replayed_by_claim_id_returns_the_same_invocations,
        f81_complete_replayed_exactly_returns_the_original_completion,
        f89_an_ignored_cancel_ends_at_the_stop_grace_when_configured_and_never_otherwise,
        f102_the_first_pending_outcome_wins_except_that_a_cancel_replaces_a_timeout,
        f105_only_progress_reports_rearm_the_progress_entry,
        f106_deleting_a_deleted_contract_is_unchanged_and_an_unknown_one_is_invalid,
        f107_a_contract_pushed_after_its_deletion_continues_its_revision_numbers,
        f108_node_leave_removes_the_node_and_makes_its_node_lease_due_now,
        f109_leases_a_backend_cannot_represent_are_rejected,
        f110_registering_a_live_reg_id_with_another_group_or_ops_is_a_conflict,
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
        f125_a_declared_error_is_returned_readable_and_a_malformed_one_is_refused,
    );
}
