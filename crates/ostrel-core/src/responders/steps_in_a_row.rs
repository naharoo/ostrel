//! The use cases of a Session as one call each, which tests drive: the steps of the product in a row, on a
//! registrations value the test holds.

use ostrel_gateway_proto::identifiers::{AttemptRef, RegId};

use super::{
    BackendError, Invocation, LeaseState, RegistrationError, ReportedResult, ResponderInstance,
    ResponderSessions, ResultRefused, SessionRegistrations,
};

impl ResponderSessions<'_> {
    /// One claim of the registration: begun, asked of the Backend and booked. Nothing when it has no credit and no
    /// claim to repeat.
    pub(crate) async fn claim(
        &self,
        instance: &ResponderInstance,
        held: &mut SessionRegistrations,
        reg_id: &RegId,
    ) -> Result<Vec<Invocation>, RegistrationError> {
        let Some(begun) = self.begin_claim(instance, held, reg_id)? else {
            return Ok(Vec::new());
        };
        let answered = self.ask_claim(&begun).await;
        Self::finish_claim(held, &begun, answered)
    }

    /// The claims the Session makes for the registration one after the other while the last has a continuation to
    /// go on from, which is what its loop does when no frame is waiting; what they took, or the first failure.
    pub(crate) async fn claim_through(
        &self,
        instance: &ResponderInstance,
        held: &mut SessionRegistrations,
        reg_id: &RegId,
    ) -> Result<Vec<Invocation>, RegistrationError> {
        let mut taken = self.claim(instance, held, reg_id).await?;
        while held.is_continuing(reg_id) {
            taken.extend(self.claim(instance, held, reg_id).await?);
        }
        Ok(taken)
    }

    /// The renewal of the leases of the Session's registrations, asked of the Backend and booked.
    pub(crate) async fn renew(
        &self,
        instance: &ResponderInstance,
        held: &mut SessionRegistrations,
    ) -> Result<Vec<(RegId, LeaseState)>, BackendError> {
        let renewals = held.renewals();
        let answered = self.ask_to_renew(&instance.session_id, &renewals).await;
        Self::book_renewal(held, answered)
    }

    /// The result of an attempt, recorded in the Backend and booked.
    pub(crate) async fn complete(
        &self,
        instance: &ResponderInstance,
        held: &mut SessionRegistrations,
        attempt: &AttemptRef,
        reported: ReportedResult,
    ) -> Result<(), ResultRefused> {
        let recorded = self
            .record_result(&instance.session_id, attempt, reported)
            .await;
        Self::book_result(held, attempt, &recorded);
        recorded
    }
}
