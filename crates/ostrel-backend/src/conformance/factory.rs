use std::sync::Arc;

use ostrel_gateway_proto::identifiers::CallId;

use crate::{Backend, BoxError, ManualClock};

/// Creates the Backends the conformance suite runs against: a new one, without state, for every test.
/// A fact a Backend may keep beside the record of a call only to answer `call_status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusFact {
    /// The timeout the call's policy gave it.
    TimeoutMs,
    /// Whether the call's payloads are encrypted.
    Encrypt,
}

pub trait BackendFactory: Sync {
    type Backend: Backend;

    /// A new Backend whose time is `clock`'s time, so tests control Backend time by moving `clock`.
    fn create(
        &self,
        clock: Arc<ManualClock>,
    ) -> impl Future<Output = Result<Self::Backend, BoxError>> + Send;

    /// Whether the Backends this makes publish notifications. The tests that hold a subscription are not run on
    /// one that does not.
    fn publishes_notifications(&self) -> bool {
        true
    }

    /// The catalogue tests, by their test names, this factory does not run yet: each is a known gap with a cause
    /// the factory's owner has recorded, and leaves the list when the cause is gone. A test that is listed counts
    /// as run in the suite's totals, so the list stays short and is read in review.
    fn deferred(&self) -> &'static [&'static str] {
        &[]
    }

    /// A new Backend like [`Self::create`]'s whose layout was never set up, for the one test that sets it up
    /// itself. A factory whose Backends have no layout to set up gives what `create` gives.
    fn create_unmigrated(
        &self,
        clock: Arc<ManualClock>,
    ) -> impl Future<Output = Result<Self::Backend, BoxError>> + Send {
        self.create(clock)
    }

    /// Loses the record of `call_id` from `backend` as a failover that lost its write would, and nothing else:
    /// every other record that names the call stays. A factory whose Backend the suite cannot do this to
    /// answers an error, so that a test that needs it fails and never passes without having lost the call.
    fn lose_call(
        &self,
        backend: &Self::Backend,
        call_id: &CallId,
    ) -> impl Future<Output = Result<(), BoxError>> + Send {
        let _ = (backend, call_id);
        std::future::ready(Err("this factory cannot lose a call".into()))
    }

    /// Removes from `backend` the `facts` it keeps beside the record of `call_id` only to answer `call_status`,
    /// as a call admitted by a node that did not keep them lacks them, and nothing else. A factory whose Backend
    /// keeps nothing of the kind, or keeps facts that nothing reads back, answers `Ok`, because forgetting them
    /// cannot be observed and the call is already as such a call is; a Backend that keeps them, reads them
    /// and cannot lose them, or finds one of them already missing, answers an error, so that a test never
    /// passes without having removed exactly what it names.
    fn forget_status_facts(
        &self,
        backend: &Self::Backend,
        call_id: &CallId,
        facts: &[StatusFact],
    ) -> impl Future<Output = Result<(), BoxError>> + Send {
        let _ = (backend, call_id, facts);
        std::future::ready(Err(
            "this factory cannot forget the facts of a status".into()
        ))
    }
}
