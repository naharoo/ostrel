use std::sync::Arc;

use ostrel_proto::identifiers::CallId;

use crate::{Backend, BoxError, ManualClock};

/// Creates the Backends the conformance suite runs against: a new one, without state, for every test.
pub trait BackendFactory: Sync {
    type Backend: Backend;

    /// A new Backend whose time is `clock`'s time, so tests control Backend time by moving `clock`.
    fn create(
        &self,
        clock: Arc<ManualClock>,
    ) -> impl Future<Output = Result<Self::Backend, BoxError>> + Send;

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
}
