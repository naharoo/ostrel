use std::sync::Arc;

use crate::{Backend, BoxError, ManualClock};

/// Creates the Backends the conformance suite runs against: a new one, without state, for every test.
pub trait BackendFactory: Sync {
    type Backend: Backend;

    /// A new Backend whose time is `clock`'s time, so tests control Backend time by moving `clock`.
    fn create(
        &self,
        clock: Arc<ManualClock>,
    ) -> impl Future<Output = Result<Self::Backend, BoxError>> + Send;
}
