//! Runs the Backend conformance suite against the Postgres Backend in six ways: on the oldest supported major
//! version and on the newest, the newest over TLS, the newest as a role that owns its schema and nothing else,
//! and the newest behind `PgBouncer` in transaction pooling with notifications off and with a direct listen URL.
//!
//! The list of tests grows with the methods the adapter implements; what is listed here is what the adapter
//! implements so far.

mod contention;
mod lapses;
mod leases;
mod migrate;
mod support;
mod variants;

use std::sync::Arc;

use ostrel_backend::conformance::{BackendFactory, CONFORMANCE_RETENTION, StatusFact};
use ostrel_backend::{Backend, BoxError, LAYOUT_VERSION, ManualClock};
use ostrel_backend_postgres::PostgresBackend;
use ostrel_gateway_proto::identifiers::CallId;
use support::{NEWEST, OLDEST, Running, Variant};
use tokio::sync::Mutex;

/// Gives every conformance test a Backend on a server of its own, in a schema of its own.
///
/// nextest runs each test in its own process, so each test starts its own server, which lives as long as the
/// factory the suite holds for the whole test. The unique schema keeps tests apart wherever tests share a
/// server (`cargo test` runs a file's tests in one process).
struct PostgresFactory {
    variant: Variant,
    tag: &'static str,
    /// Whether a test's Backend finds its schema migrated; only the test of `migrate` itself wants it new.
    migrated: bool,
    running: Mutex<Option<Running>>,
}

impl PostgresFactory {
    fn new(variant: Variant, tag: &'static str) -> Self {
        Self {
            variant,
            tag,
            migrated: true,
            running: Mutex::new(None),
        }
    }

    fn unmigrated(variant: Variant, tag: &'static str) -> Self {
        Self {
            migrated: false,
            ..Self::new(variant, tag)
        }
    }
}

impl BackendFactory for PostgresFactory {
    type Backend = PostgresBackend;

    async fn create(&self, clock: Arc<ManualClock>) -> Result<PostgresBackend, BoxError> {
        let mut running = self.running.lock().await;
        if running.is_none() {
            *running = Some(support::start(self.variant, self.tag).await?);
        }
        let server = running.as_ref().ok_or("the server did not start")?;
        let schema = format!("conformance_{}", uuid::Uuid::now_v7().simple());
        server.prepare_schema(&schema).await?;
        let backend = PostgresBackend::connect_with_clock(
            server
                .settings(&schema)?
                .with_retention(CONFORMANCE_RETENTION),
            clock,
        )
        .await?;
        if self.migrated {
            backend.migrate(LAYOUT_VERSION).await?;
        }
        Ok(backend)
    }

    async fn lose_call(&self, backend: &PostgresBackend, call_id: &CallId) -> Result<(), BoxError> {
        Ok(backend.lose_call(call_id).await?)
    }

    async fn forget_status_facts(
        &self,
        backend: &PostgresBackend,
        call_id: &CallId,
        facts: &[StatusFact],
    ) -> Result<(), BoxError> {
        let fields: Vec<&str> = facts
            .iter()
            .map(|fact| match fact {
                StatusFact::TimeoutMs => "timeout_ms",
                StatusFact::Encrypt => "encrypt",
            })
            .collect();
        backend.forget_status_facts(call_id, &fields).await?;
        Ok(())
    }
}

mod on_postgres_15 {
    ostrel_backend::run_conformance!(
        super::PostgresFactory::new(super::Variant::Plain, super::OLDEST);
        f1_now_is_monotonic_non_decreasing,
        f2_put_revision_first_write_is_revision_1_at_seq_1,
        f3_put_revision_with_the_latest_content_hash_is_unchanged,
        f4_put_revision_with_a_stale_expect_seq_is_a_seq_mismatch,
        f5_contracts_since_returns_the_latest_state_of_contracts_changed_after_it,
        f6_delete_contract_removes_its_revisions_and_reports_it_deleted,
        f7_revisions_lists_a_contract_history_oldest_first,
        f8_concurrent_pushes_at_the_same_seq_write_exactly_one,
        f106_deleting_a_deleted_contract_is_unchanged_and_an_unknown_one_is_invalid,
        f107_a_contract_pushed_after_its_deletion_continues_its_revision_numbers,
        f412_a_contract_whose_op_has_a_live_registration_is_not_deleted_and_the_ops_in_use_are_named,
        f414_a_registration_that_was_deregistered_or_whose_lease_ended_is_no_use_and_the_use_is_read_at_the_deletion,
        f415_a_stale_sequence_a_deleted_contract_or_an_unknown_one_is_answered_before_use_is_looked_at,
        f376_a_revision_within_the_retained_count_is_kept_whatever_its_age,
        f377_a_revision_beyond_the_count_is_kept_until_the_bound_has_passed_since_it_stopped_being_the_latest,
        f378_the_latest_revision_is_never_swept_however_old,
        f379_the_revisions_of_two_contracts_are_swept_independently,
        f381_a_revision_sweep_leaves_the_contracts_sequence_and_the_revision_numbers_as_they_were,
        f405_a_heartbeat_publishes_the_counts_of_its_node_and_nodes_answers_them_with_the_end_of_the_lease,
        f109_leases_a_backend_cannot_represent_are_rejected,
        f10_register_is_idempotent_by_reg_id,
        f11_registering_again_rebinds_the_registration_to_its_new_session_and_node,
        f12_renew_extends_the_lease_of_live_registrations,
        f13_an_expired_registration_is_absent_from_members_without_a_sweep,
        f14_deregister_removes_the_registration,
        f411_a_deregistration_says_whether_it_removed_a_live_registration,
        f16_advertised_credits_are_reflected_in_members_and_registrations,
        f110_registering_a_live_reg_id_with_another_group_or_ops_is_a_conflict,
        f112_registrations_lists_live_registrations_by_filter_in_pages,
        f113_register_rejects_a_registration_without_ops_or_with_a_repeated_op,
        f137_a_registration_records_its_owning_client_and_only_that_client_may_rebind_it,
        f372_a_registrations_listing_filtered_by_node_lists_that_nodes_registrations_only,
        f373_a_registration_keeps_the_sdk_its_session_declared,
        f388_the_sampler_lease_is_granted_when_free_and_never_taken_from_a_live_holder,
        f389_a_holder_that_acquires_again_renews_its_lease_from_now_for_the_ttl_it_names,
        f390_a_sampler_lease_passes_on_exactly_when_its_ttl_has_passed,
        f391_a_release_passes_the_lease_on_at_once_and_a_release_by_a_non_holder_changes_nothing,
        f392_nodes_racing_for_the_sampler_lease_get_exactly_one_holder,
        f393_a_sampler_ttl_the_backend_cannot_represent_is_invalid_and_changes_nothing,
        f394_the_counts_of_a_backend_that_holds_nothing_are_empty,
        f398_a_registration_counts_for_each_op_it_serves_until_it_ends_or_its_lease_has_passed,
        f399_a_registration_whose_lease_has_passed_is_not_counted_with_or_without_a_sweep,
    );

    mod unmigrated {
        ostrel_backend::run_conformance!(
            super::super::PostgresFactory::unmigrated(super::super::Variant::Plain, super::super::OLDEST);
            f114_migrate_sets_the_layout_version_idempotently,
        );
    }
}

mod on_postgres_newest {
    ostrel_backend::run_conformance!(
        super::PostgresFactory::new(super::Variant::Plain, super::NEWEST);
        f1_now_is_monotonic_non_decreasing,
        f2_put_revision_first_write_is_revision_1_at_seq_1,
        f3_put_revision_with_the_latest_content_hash_is_unchanged,
        f4_put_revision_with_a_stale_expect_seq_is_a_seq_mismatch,
        f5_contracts_since_returns_the_latest_state_of_contracts_changed_after_it,
        f6_delete_contract_removes_its_revisions_and_reports_it_deleted,
        f7_revisions_lists_a_contract_history_oldest_first,
        f8_concurrent_pushes_at_the_same_seq_write_exactly_one,
        f106_deleting_a_deleted_contract_is_unchanged_and_an_unknown_one_is_invalid,
        f107_a_contract_pushed_after_its_deletion_continues_its_revision_numbers,
        f412_a_contract_whose_op_has_a_live_registration_is_not_deleted_and_the_ops_in_use_are_named,
        f414_a_registration_that_was_deregistered_or_whose_lease_ended_is_no_use_and_the_use_is_read_at_the_deletion,
        f415_a_stale_sequence_a_deleted_contract_or_an_unknown_one_is_answered_before_use_is_looked_at,
        f376_a_revision_within_the_retained_count_is_kept_whatever_its_age,
        f377_a_revision_beyond_the_count_is_kept_until_the_bound_has_passed_since_it_stopped_being_the_latest,
        f378_the_latest_revision_is_never_swept_however_old,
        f379_the_revisions_of_two_contracts_are_swept_independently,
        f381_a_revision_sweep_leaves_the_contracts_sequence_and_the_revision_numbers_as_they_were,
        f405_a_heartbeat_publishes_the_counts_of_its_node_and_nodes_answers_them_with_the_end_of_the_lease,
        f109_leases_a_backend_cannot_represent_are_rejected,
        f10_register_is_idempotent_by_reg_id,
        f11_registering_again_rebinds_the_registration_to_its_new_session_and_node,
        f12_renew_extends_the_lease_of_live_registrations,
        f13_an_expired_registration_is_absent_from_members_without_a_sweep,
        f14_deregister_removes_the_registration,
        f411_a_deregistration_says_whether_it_removed_a_live_registration,
        f16_advertised_credits_are_reflected_in_members_and_registrations,
        f110_registering_a_live_reg_id_with_another_group_or_ops_is_a_conflict,
        f112_registrations_lists_live_registrations_by_filter_in_pages,
        f113_register_rejects_a_registration_without_ops_or_with_a_repeated_op,
        f137_a_registration_records_its_owning_client_and_only_that_client_may_rebind_it,
        f372_a_registrations_listing_filtered_by_node_lists_that_nodes_registrations_only,
        f373_a_registration_keeps_the_sdk_its_session_declared,
        f388_the_sampler_lease_is_granted_when_free_and_never_taken_from_a_live_holder,
        f389_a_holder_that_acquires_again_renews_its_lease_from_now_for_the_ttl_it_names,
        f390_a_sampler_lease_passes_on_exactly_when_its_ttl_has_passed,
        f391_a_release_passes_the_lease_on_at_once_and_a_release_by_a_non_holder_changes_nothing,
        f392_nodes_racing_for_the_sampler_lease_get_exactly_one_holder,
        f393_a_sampler_ttl_the_backend_cannot_represent_is_invalid_and_changes_nothing,
        f394_the_counts_of_a_backend_that_holds_nothing_are_empty,
        f398_a_registration_counts_for_each_op_it_serves_until_it_ends_or_its_lease_has_passed,
        f399_a_registration_whose_lease_has_passed_is_not_counted_with_or_without_a_sweep,
    );

    mod unmigrated {
        ostrel_backend::run_conformance!(
            super::super::PostgresFactory::unmigrated(super::super::Variant::Plain, super::super::NEWEST);
            f114_migrate_sets_the_layout_version_idempotently,
        );
    }
}

mod on_postgres_newest_over_tls {
    ostrel_backend::run_conformance!(
        super::PostgresFactory::new(super::Variant::Tls, super::NEWEST);
        f1_now_is_monotonic_non_decreasing,
        f2_put_revision_first_write_is_revision_1_at_seq_1,
        f3_put_revision_with_the_latest_content_hash_is_unchanged,
        f4_put_revision_with_a_stale_expect_seq_is_a_seq_mismatch,
        f5_contracts_since_returns_the_latest_state_of_contracts_changed_after_it,
        f6_delete_contract_removes_its_revisions_and_reports_it_deleted,
        f7_revisions_lists_a_contract_history_oldest_first,
        f8_concurrent_pushes_at_the_same_seq_write_exactly_one,
        f106_deleting_a_deleted_contract_is_unchanged_and_an_unknown_one_is_invalid,
        f107_a_contract_pushed_after_its_deletion_continues_its_revision_numbers,
        f412_a_contract_whose_op_has_a_live_registration_is_not_deleted_and_the_ops_in_use_are_named,
        f414_a_registration_that_was_deregistered_or_whose_lease_ended_is_no_use_and_the_use_is_read_at_the_deletion,
        f415_a_stale_sequence_a_deleted_contract_or_an_unknown_one_is_answered_before_use_is_looked_at,
        f376_a_revision_within_the_retained_count_is_kept_whatever_its_age,
        f377_a_revision_beyond_the_count_is_kept_until_the_bound_has_passed_since_it_stopped_being_the_latest,
        f378_the_latest_revision_is_never_swept_however_old,
        f379_the_revisions_of_two_contracts_are_swept_independently,
        f381_a_revision_sweep_leaves_the_contracts_sequence_and_the_revision_numbers_as_they_were,
        f405_a_heartbeat_publishes_the_counts_of_its_node_and_nodes_answers_them_with_the_end_of_the_lease,
        f109_leases_a_backend_cannot_represent_are_rejected,
        f10_register_is_idempotent_by_reg_id,
        f11_registering_again_rebinds_the_registration_to_its_new_session_and_node,
        f12_renew_extends_the_lease_of_live_registrations,
        f13_an_expired_registration_is_absent_from_members_without_a_sweep,
        f14_deregister_removes_the_registration,
        f411_a_deregistration_says_whether_it_removed_a_live_registration,
        f16_advertised_credits_are_reflected_in_members_and_registrations,
        f110_registering_a_live_reg_id_with_another_group_or_ops_is_a_conflict,
        f112_registrations_lists_live_registrations_by_filter_in_pages,
        f113_register_rejects_a_registration_without_ops_or_with_a_repeated_op,
        f137_a_registration_records_its_owning_client_and_only_that_client_may_rebind_it,
        f372_a_registrations_listing_filtered_by_node_lists_that_nodes_registrations_only,
        f373_a_registration_keeps_the_sdk_its_session_declared,
        f388_the_sampler_lease_is_granted_when_free_and_never_taken_from_a_live_holder,
        f389_a_holder_that_acquires_again_renews_its_lease_from_now_for_the_ttl_it_names,
        f390_a_sampler_lease_passes_on_exactly_when_its_ttl_has_passed,
        f391_a_release_passes_the_lease_on_at_once_and_a_release_by_a_non_holder_changes_nothing,
        f392_nodes_racing_for_the_sampler_lease_get_exactly_one_holder,
        f393_a_sampler_ttl_the_backend_cannot_represent_is_invalid_and_changes_nothing,
        f394_the_counts_of_a_backend_that_holds_nothing_are_empty,
        f398_a_registration_counts_for_each_op_it_serves_until_it_ends_or_its_lease_has_passed,
        f399_a_registration_whose_lease_has_passed_is_not_counted_with_or_without_a_sweep,
    );

    mod unmigrated {
        ostrel_backend::run_conformance!(
            super::super::PostgresFactory::unmigrated(super::super::Variant::Tls, super::super::NEWEST);
            f114_migrate_sets_the_layout_version_idempotently,
        );
    }
}

/// The role the operations guide gives the nodes: the owner of its schema, with no privilege on the database.
mod on_postgres_newest_least_privilege {
    ostrel_backend::run_conformance!(
        super::PostgresFactory::new(super::Variant::LeastPrivilege, super::NEWEST);
        f1_now_is_monotonic_non_decreasing,
        f2_put_revision_first_write_is_revision_1_at_seq_1,
        f3_put_revision_with_the_latest_content_hash_is_unchanged,
        f4_put_revision_with_a_stale_expect_seq_is_a_seq_mismatch,
        f5_contracts_since_returns_the_latest_state_of_contracts_changed_after_it,
        f6_delete_contract_removes_its_revisions_and_reports_it_deleted,
        f7_revisions_lists_a_contract_history_oldest_first,
        f8_concurrent_pushes_at_the_same_seq_write_exactly_one,
        f106_deleting_a_deleted_contract_is_unchanged_and_an_unknown_one_is_invalid,
        f107_a_contract_pushed_after_its_deletion_continues_its_revision_numbers,
        f412_a_contract_whose_op_has_a_live_registration_is_not_deleted_and_the_ops_in_use_are_named,
        f414_a_registration_that_was_deregistered_or_whose_lease_ended_is_no_use_and_the_use_is_read_at_the_deletion,
        f415_a_stale_sequence_a_deleted_contract_or_an_unknown_one_is_answered_before_use_is_looked_at,
        f376_a_revision_within_the_retained_count_is_kept_whatever_its_age,
        f377_a_revision_beyond_the_count_is_kept_until_the_bound_has_passed_since_it_stopped_being_the_latest,
        f378_the_latest_revision_is_never_swept_however_old,
        f379_the_revisions_of_two_contracts_are_swept_independently,
        f381_a_revision_sweep_leaves_the_contracts_sequence_and_the_revision_numbers_as_they_were,
        f405_a_heartbeat_publishes_the_counts_of_its_node_and_nodes_answers_them_with_the_end_of_the_lease,
        f109_leases_a_backend_cannot_represent_are_rejected,
        f10_register_is_idempotent_by_reg_id,
        f11_registering_again_rebinds_the_registration_to_its_new_session_and_node,
        f12_renew_extends_the_lease_of_live_registrations,
        f13_an_expired_registration_is_absent_from_members_without_a_sweep,
        f14_deregister_removes_the_registration,
        f411_a_deregistration_says_whether_it_removed_a_live_registration,
        f16_advertised_credits_are_reflected_in_members_and_registrations,
        f110_registering_a_live_reg_id_with_another_group_or_ops_is_a_conflict,
        f112_registrations_lists_live_registrations_by_filter_in_pages,
        f113_register_rejects_a_registration_without_ops_or_with_a_repeated_op,
        f137_a_registration_records_its_owning_client_and_only_that_client_may_rebind_it,
        f372_a_registrations_listing_filtered_by_node_lists_that_nodes_registrations_only,
        f373_a_registration_keeps_the_sdk_its_session_declared,
        f388_the_sampler_lease_is_granted_when_free_and_never_taken_from_a_live_holder,
        f389_a_holder_that_acquires_again_renews_its_lease_from_now_for_the_ttl_it_names,
        f390_a_sampler_lease_passes_on_exactly_when_its_ttl_has_passed,
        f391_a_release_passes_the_lease_on_at_once_and_a_release_by_a_non_holder_changes_nothing,
        f392_nodes_racing_for_the_sampler_lease_get_exactly_one_holder,
        f393_a_sampler_ttl_the_backend_cannot_represent_is_invalid_and_changes_nothing,
        f394_the_counts_of_a_backend_that_holds_nothing_are_empty,
        f398_a_registration_counts_for_each_op_it_serves_until_it_ends_or_its_lease_has_passed,
        f399_a_registration_whose_lease_has_passed_is_not_counted_with_or_without_a_sweep,
    );

    mod unmigrated {
        ostrel_backend::run_conformance!(
            super::super::PostgresFactory::unmigrated(super::super::Variant::LeastPrivilege, super::super::NEWEST);
            f114_migrate_sets_the_layout_version_idempotently,
        );
    }
}

mod on_pgbouncer_transaction_mode {
    ostrel_backend::run_conformance!(
        super::PostgresFactory::new(super::Variant::PgBouncer, super::NEWEST);
        f1_now_is_monotonic_non_decreasing,
        f2_put_revision_first_write_is_revision_1_at_seq_1,
        f3_put_revision_with_the_latest_content_hash_is_unchanged,
        f4_put_revision_with_a_stale_expect_seq_is_a_seq_mismatch,
        f5_contracts_since_returns_the_latest_state_of_contracts_changed_after_it,
        f6_delete_contract_removes_its_revisions_and_reports_it_deleted,
        f7_revisions_lists_a_contract_history_oldest_first,
        f8_concurrent_pushes_at_the_same_seq_write_exactly_one,
        f106_deleting_a_deleted_contract_is_unchanged_and_an_unknown_one_is_invalid,
        f107_a_contract_pushed_after_its_deletion_continues_its_revision_numbers,
        f412_a_contract_whose_op_has_a_live_registration_is_not_deleted_and_the_ops_in_use_are_named,
        f414_a_registration_that_was_deregistered_or_whose_lease_ended_is_no_use_and_the_use_is_read_at_the_deletion,
        f415_a_stale_sequence_a_deleted_contract_or_an_unknown_one_is_answered_before_use_is_looked_at,
        f376_a_revision_within_the_retained_count_is_kept_whatever_its_age,
        f377_a_revision_beyond_the_count_is_kept_until_the_bound_has_passed_since_it_stopped_being_the_latest,
        f378_the_latest_revision_is_never_swept_however_old,
        f379_the_revisions_of_two_contracts_are_swept_independently,
        f381_a_revision_sweep_leaves_the_contracts_sequence_and_the_revision_numbers_as_they_were,
        f405_a_heartbeat_publishes_the_counts_of_its_node_and_nodes_answers_them_with_the_end_of_the_lease,
        f109_leases_a_backend_cannot_represent_are_rejected,
        f10_register_is_idempotent_by_reg_id,
        f11_registering_again_rebinds_the_registration_to_its_new_session_and_node,
        f12_renew_extends_the_lease_of_live_registrations,
        f13_an_expired_registration_is_absent_from_members_without_a_sweep,
        f14_deregister_removes_the_registration,
        f411_a_deregistration_says_whether_it_removed_a_live_registration,
        f16_advertised_credits_are_reflected_in_members_and_registrations,
        f110_registering_a_live_reg_id_with_another_group_or_ops_is_a_conflict,
        f112_registrations_lists_live_registrations_by_filter_in_pages,
        f113_register_rejects_a_registration_without_ops_or_with_a_repeated_op,
        f137_a_registration_records_its_owning_client_and_only_that_client_may_rebind_it,
        f372_a_registrations_listing_filtered_by_node_lists_that_nodes_registrations_only,
        f373_a_registration_keeps_the_sdk_its_session_declared,
        f388_the_sampler_lease_is_granted_when_free_and_never_taken_from_a_live_holder,
        f389_a_holder_that_acquires_again_renews_its_lease_from_now_for_the_ttl_it_names,
        f390_a_sampler_lease_passes_on_exactly_when_its_ttl_has_passed,
        f391_a_release_passes_the_lease_on_at_once_and_a_release_by_a_non_holder_changes_nothing,
        f392_nodes_racing_for_the_sampler_lease_get_exactly_one_holder,
        f393_a_sampler_ttl_the_backend_cannot_represent_is_invalid_and_changes_nothing,
        f394_the_counts_of_a_backend_that_holds_nothing_are_empty,
        f398_a_registration_counts_for_each_op_it_serves_until_it_ends_or_its_lease_has_passed,
        f399_a_registration_whose_lease_has_passed_is_not_counted_with_or_without_a_sweep,
    );

    mod unmigrated {
        ostrel_backend::run_conformance!(
            super::super::PostgresFactory::unmigrated(super::super::Variant::PgBouncer, super::super::NEWEST);
            f114_migrate_sets_the_layout_version_idempotently,
        );
    }
}

mod on_pgbouncer_with_direct_listen_url {
    ostrel_backend::run_conformance!(
        super::PostgresFactory::new(super::Variant::PgBouncerWithDirectListenUrl, super::NEWEST);
        f1_now_is_monotonic_non_decreasing,
        f2_put_revision_first_write_is_revision_1_at_seq_1,
        f3_put_revision_with_the_latest_content_hash_is_unchanged,
        f4_put_revision_with_a_stale_expect_seq_is_a_seq_mismatch,
        f5_contracts_since_returns_the_latest_state_of_contracts_changed_after_it,
        f6_delete_contract_removes_its_revisions_and_reports_it_deleted,
        f7_revisions_lists_a_contract_history_oldest_first,
        f8_concurrent_pushes_at_the_same_seq_write_exactly_one,
        f106_deleting_a_deleted_contract_is_unchanged_and_an_unknown_one_is_invalid,
        f107_a_contract_pushed_after_its_deletion_continues_its_revision_numbers,
        f412_a_contract_whose_op_has_a_live_registration_is_not_deleted_and_the_ops_in_use_are_named,
        f414_a_registration_that_was_deregistered_or_whose_lease_ended_is_no_use_and_the_use_is_read_at_the_deletion,
        f415_a_stale_sequence_a_deleted_contract_or_an_unknown_one_is_answered_before_use_is_looked_at,
        f376_a_revision_within_the_retained_count_is_kept_whatever_its_age,
        f377_a_revision_beyond_the_count_is_kept_until_the_bound_has_passed_since_it_stopped_being_the_latest,
        f378_the_latest_revision_is_never_swept_however_old,
        f379_the_revisions_of_two_contracts_are_swept_independently,
        f381_a_revision_sweep_leaves_the_contracts_sequence_and_the_revision_numbers_as_they_were,
        f405_a_heartbeat_publishes_the_counts_of_its_node_and_nodes_answers_them_with_the_end_of_the_lease,
        f109_leases_a_backend_cannot_represent_are_rejected,
        f10_register_is_idempotent_by_reg_id,
        f11_registering_again_rebinds_the_registration_to_its_new_session_and_node,
        f12_renew_extends_the_lease_of_live_registrations,
        f13_an_expired_registration_is_absent_from_members_without_a_sweep,
        f14_deregister_removes_the_registration,
        f411_a_deregistration_says_whether_it_removed_a_live_registration,
        f16_advertised_credits_are_reflected_in_members_and_registrations,
        f110_registering_a_live_reg_id_with_another_group_or_ops_is_a_conflict,
        f112_registrations_lists_live_registrations_by_filter_in_pages,
        f113_register_rejects_a_registration_without_ops_or_with_a_repeated_op,
        f137_a_registration_records_its_owning_client_and_only_that_client_may_rebind_it,
        f372_a_registrations_listing_filtered_by_node_lists_that_nodes_registrations_only,
        f373_a_registration_keeps_the_sdk_its_session_declared,
        f388_the_sampler_lease_is_granted_when_free_and_never_taken_from_a_live_holder,
        f389_a_holder_that_acquires_again_renews_its_lease_from_now_for_the_ttl_it_names,
        f390_a_sampler_lease_passes_on_exactly_when_its_ttl_has_passed,
        f391_a_release_passes_the_lease_on_at_once_and_a_release_by_a_non_holder_changes_nothing,
        f392_nodes_racing_for_the_sampler_lease_get_exactly_one_holder,
        f393_a_sampler_ttl_the_backend_cannot_represent_is_invalid_and_changes_nothing,
        f394_the_counts_of_a_backend_that_holds_nothing_are_empty,
        f398_a_registration_counts_for_each_op_it_serves_until_it_ends_or_its_lease_has_passed,
        f399_a_registration_whose_lease_has_passed_is_not_counted_with_or_without_a_sweep,
    );

    mod unmigrated {
        ostrel_backend::run_conformance!(
            super::super::PostgresFactory::unmigrated(super::super::Variant::PgBouncerWithDirectListenUrl, super::super::NEWEST);
            f114_migrate_sets_the_layout_version_idempotently,
        );
    }
}
