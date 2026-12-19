//! The operator's forced removal of a registration.
//!
//! The removal first finds the registration in the live listing, to answer what it was, and then asks the
//! Backend to remove it, which says whether it removed a live registration: of two operators who race one
//! removal only the one the Backend answers `Removed` has removed it. Nothing here bars the Session that held
//! the registration from registering again.

use std::num::NonZeroU32;

use ostrel_backend::types::{Deregistration, Page, RegFilter, Registration};
use ostrel_backend::{Backend, BackendError};
use ostrel_gateway_proto::identifiers::RegId;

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
    /// id, and none when the registration ended, or another removal took it, between the listing and this
    /// removal. Its Session learns at its next heartbeat that the lease is gone.
    pub async fn remove(&self, reg_id: RegId) -> Result<Option<Registration>, BackendError> {
        let Some(held) = self.find(reg_id).await? else {
            return Ok(None);
        };
        Ok(match self.backend.deregister(&reg_id).await? {
            Deregistration::Removed => Some(held),
            Deregistration::Absent => None,
        })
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
