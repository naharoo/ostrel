//! The operator's forced removal of a registration.
//!
//! The Backend removes a registration by its id and says nothing of one it does not hold, so the removal
//! first finds the registration in the live listing: a removal that answered "removed" for an id nobody
//! holds would tell an operator something false. Nothing here bars the Session that held the registration
//! from registering again.

use std::num::NonZeroU32;

use ostrel_backend::types::{Page, RegFilter, Registration};
use ostrel_backend::{Backend, BackendError};
use ostrel_proto::identifiers::RegId;

/// How many registrations one listing of a removal asks for.
const PAGE_SIZE: NonZeroU32 = match NonZeroU32::new(500) {
    Some(size) => size,
    None => NonZeroU32::MIN,
};

/// The removals the control plane makes.
pub struct RegistrationRemovals<'a> {
    backend: &'a dyn Backend,
}

impl<'a> RegistrationRemovals<'a> {
    pub fn new(backend: &'a dyn Backend) -> Self {
        Self { backend }
    }

    /// Removes the live registration `reg_id` and answers what it was; none when no live registration has that
    /// id. Its Session learns at its next heartbeat that the lease is gone. A registration that ended between
    /// the listing and the removal is removed as the Backend removes any: the removal is idempotent.
    pub async fn remove(&self, reg_id: RegId) -> Result<Option<Registration>, BackendError> {
        let Some(held) = self.find(reg_id).await? else {
            return Ok(None);
        };
        self.backend.deregister(&reg_id).await?;
        Ok(Some(held))
    }

    async fn find(&self, reg_id: RegId) -> Result<Option<Registration>, BackendError> {
        let mut after = None;
        loop {
            let page = Page {
                after,
                limit: PAGE_SIZE,
            };
            let listed = self
                .backend
                .registrations(RegFilter::default(), page)
                .await?;
            if let Some(found) = listed
                .items
                .into_iter()
                .find(|info| info.registration.reg_id == reg_id)
            {
                return Ok(Some(found.registration));
            }
            match listed.next {
                Some(next) => after = Some(next),
                None => return Ok(None),
            }
        }
    }
}

#[cfg(test)]
#[path = "registration_removal_test.rs"]
mod registration_removal_test;
