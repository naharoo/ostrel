//! The conformance suite: the executable specification every Backend adapter must pass, with the fixture and
//! fault injection its tests use.
//!
//! An adapter runs the suite from its own tests with a [`BackendFactory`] and [`run_conformance!`]. Each
//! catalogue test is a public `async fn` named with its immutable catalogue code (`f1_…`), so the catalogue
//! maps one-to-one to tests.
//!
//! [`run_conformance!`]: crate::run_conformance

mod contracts;
mod events;
mod every_method;
mod factory;
mod faults;
mod faulty_backend;
mod fixture;
mod membership;
mod meta;
mod nodes;
#[cfg(test)]
mod recording_backend;
mod samples;

use std::time::Duration;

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
pub use every_method::{MethodCall, call_every_method};
pub use factory::BackendFactory;
pub use faults::{Faults, InjectedFault};
pub use faulty_backend::FaultyBackend;
pub use fixture::{ConformanceFixture, conformance_start};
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
};
pub use meta::{
    f1_now_is_monotonic_non_decreasing, f114_migrate_sets_the_layout_version_idempotently,
};
pub use nodes::{
    f9_node_heartbeat_keeps_a_node_listed_until_its_node_lease_expires,
    f108_node_leave_removes_the_node_and_makes_its_node_lease_due_now,
    f109_leases_a_backend_cannot_represent_are_rejected,
};

use crate::{BackendError, BoxError, ManualClockError};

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
            f106_deleting_a_deleted_contract_is_unchanged_and_an_unknown_one_is_invalid,
            f107_a_contract_pushed_after_its_deletion_continues_its_revision_numbers,
            f108_node_leave_removes_the_node_and_makes_its_node_lease_due_now,
            f109_leases_a_backend_cannot_represent_are_rejected,
            f110_registering_a_live_reg_id_with_another_group_or_ops_is_a_conflict,
            f111_contract_changes_are_published_on_the_contracts_channel,
            f112_registrations_lists_live_registrations_by_filter_in_pages,
            f113_register_rejects_a_registration_without_ops_or_with_a_repeated_op,
            f114_migrate_sets_the_layout_version_idempotently,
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
