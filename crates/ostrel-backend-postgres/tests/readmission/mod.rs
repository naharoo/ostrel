//! A call id admitted again after its call expired is a new call in every table, and a step for an expired call
//! is answered as for a call that is not there, whatever rows of it survive.

use std::time::Duration;

use crate::admission::{START, call};
use crate::contention::{Rig, registration, rig};
use crate::queues::{calls_of, claiming, to_group};
use ostrel_backend::types::{
    Admission, CallState, ClaimId, DispatchedClaim, LocalClaim, Made, NotClaimed, Transition,
};
use ostrel_backend::{Backend, BoxError};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_values::NodeId;

async fn rows(rig: &Rig, table: &str, call_id: &CallId) -> Result<i64, BoxError> {
    rig.count(&format!(
        "SELECT count(*) FROM \"{}\".{table} WHERE call_id = '{call_id}'",
        rig.schema
    ))
    .await
}

/// Makes the call expire at `START - 1` and leaves in its row every value a first life could have written.
async fn expire_with_leftovers(rig: &Rig, call_id: &CallId) -> Result<(), BoxError> {
    let admin = rig.connection().await?;
    admin
        .client
        .batch_execute(&format!(
            "UPDATE \"{}\".calls SET expires_at = {}, wait_until = 7, wait_due = 8, collect = 'ALL', \
             prefer_labels = '{{zone,a}}', prefer_wait = 9 WHERE call_id = '{call_id}'",
            rig.schema,
            START - 1
        ))
        .await?;
    Ok(())
}

#[tokio::test]
async fn a_call_id_admitted_again_after_its_expiry_leaves_nothing_of_the_first_call_and_is_claimed_as_a_new_one()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let registered = registration(NodeId::generate())?;
    rig.backend.register(registered.clone()).await?;
    let new = call(None)?;
    rig.backend.admit(new.clone()).await?;
    rig.backend
        .dispatch(&new.call_id, to_group("default", 1)?)
        .await?;
    let first = rig
        .backend
        .claim_invocations(claiming(&registered, "claim-1", 1)?)
        .await?;
    assert_eq!(calls_of(&first), vec![new.call_id]);
    expire_with_leftovers(&rig, &new.call_id).await?;

    let again = rig.backend.admit(new.clone()).await?;

    assert_eq!(
        again,
        Admission::Admitted {
            call_id: new.call_id,
            made: Made::New
        }
    );
    for table in ["attempts", "dispatched_attempts", "invocations"] {
        assert_eq!(
            rows(&rig, table, &new.call_id).await?,
            0,
            "nothing of the first call is left in {table}"
        );
    }
    assert_eq!(
        rig.count(&format!(
            "SELECT count(*) FROM \"{}\".calls WHERE call_id = '{}' AND expires_at IS NULL AND wait_until IS NULL \
             AND wait_due IS NULL AND collect IS NULL AND prefer_labels IS NULL AND prefer_wait IS NULL",
            rig.schema, new.call_id
        ))
        .await?,
        1,
        "every column of the row is the new call's"
    );
    let record = rig.backend.call(&new.call_id).await?.ok_or("no record")?;
    assert_eq!(
        (
            record.state,
            record.wait_until,
            record.collect,
            record.branches.len()
        ),
        (CallState::Admitted, None, None, 1)
    );
    rig.backend
        .dispatch(&new.call_id, to_group("default", 2)?)
        .await?;
    let second = rig
        .backend
        .claim_invocations(claiming(&registered, "claim-2", 1)?)
        .await?;
    assert_eq!(
        calls_of(&second),
        vec![new.call_id],
        "the new call is claimed, the first one's attempt does not abort the claim"
    );
    Ok(())
}

#[tokio::test]
async fn a_call_id_admitted_again_while_its_invocation_still_waits_in_a_queue_is_queued_once() -> Result<(), BoxError>
{
    let rig = rig(Duration::from_secs(30)).await?;
    let registered = registration(NodeId::generate())?;
    rig.backend.register(registered.clone()).await?;
    let new = call(None)?;
    rig.backend.admit(new.clone()).await?;
    rig.backend
        .dispatch(&new.call_id, to_group("default", 1)?)
        .await?;
    expire_with_leftovers(&rig, &new.call_id).await?;

    rig.backend.admit(new.clone()).await?;
    rig.backend
        .dispatch(&new.call_id, to_group("default", 2)?)
        .await?;

    assert_eq!(
        rows(&rig, "invocations", &new.call_id).await?,
        1,
        "the invocation of the first call went with it"
    );
    let claimed = rig
        .backend
        .claim_invocations(claiming(&registered, "claim-1", 4)?)
        .await?;
    assert_eq!(calls_of(&claimed), vec![new.call_id]);
    Ok(())
}

#[tokio::test]
async fn a_step_for_a_call_that_has_expired_is_stale_and_writes_nothing_whatever_rows_of_it_survive()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let registered = registration(NodeId::generate())?;
    rig.backend.register(registered.clone()).await?;
    let new = call(None)?;
    rig.backend.admit(new.clone()).await?;
    expire_with_leftovers(&rig, &new.call_id).await?;

    let stepped = rig
        .backend
        .dispatch_and_claim(
            &new.call_id,
            to_group("default", 1)?,
            LocalClaim {
                claim_id: ClaimId::try_from("claim-1")?,
                reg_id: registered.reg_id,
                session_id: registered.session_id.clone(),
                node_id: registered.node_id,
                lease_ttl: Duration::from_secs(30),
            },
        )
        .await?;

    assert_eq!(
        stepped,
        DispatchedClaim::Dispatched {
            transition: Transition::Stale,
            because: NotClaimed::CallNotAdmitted
        }
    );
    assert_eq!(rows(&rig, "invocations", &new.call_id).await?, 0);
    Ok(())
}
