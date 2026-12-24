//! What `call(id)` reads back of a Broadcast: the Collect Policy it was dispatched with and its branches in the
//! order the dispatch named their groups.

use std::num::NonZeroU32;
use std::time::Duration;

use crate::admission::{START, at, call};
use crate::contention::rig;
use ostrel_backend::types::{
    BranchTarget, CollectRule, DispatchSpec, NewCall, SpanId, Target, Transition,
};
use ostrel_backend::{Backend, BoxError};
use ostrel_gateway_proto::identifiers::{AttemptNumber, Branch, GroupName};
use ostrel_gateway_proto::ostrel::Dispatch;

fn broadcast() -> Result<NewCall, BoxError> {
    let mut broadcast = call(None)?;
    if let Some(policy) = broadcast.record.policy.as_mut() {
        policy.dispatch = Dispatch::Broadcast.into();
    }
    Ok(broadcast)
}

fn to_groups(names: &[&str], rule: CollectRule) -> Result<DispatchSpec, BoxError> {
    let mut branches = Vec::new();
    for (index, name) in names.iter().enumerate() {
        let span = u8::try_from(index)? + 1;
        branches.push(BranchTarget {
            group: name.parse::<GroupName>()?,
            span_id: SpanId::try_from([span; 8])?,
        });
    }
    Ok(DispatchSpec {
        target: Target::Broadcast { branches },
        attempt: AttemptNumber::try_from(1)?,
        queue_expires_at: at(START + 30_000_000)?,
        avoid_session: None,
        collect: Some(rule),
        prefer: None,
    })
}

#[tokio::test]
async fn a_broadcast_record_reports_the_collect_policy_it_was_dispatched_with_whatever_the_rule()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let rules = [
        CollectRule::All,
        CollectRule::FirstOk,
        CollectRule::Quorum(NonZeroU32::new(2).ok_or("two votes")?),
    ];

    let mut read = Vec::new();
    for rule in rules {
        let new = broadcast()?;
        rig.backend.admit(new.clone()).await?;
        let before = rig.backend.call(&new.call_id).await?.ok_or("no record")?;
        let dispatched = rig
            .backend
            .dispatch(&new.call_id, to_groups(&["eu", "us"], rule)?)
            .await?;
        assert!(
            matches!(dispatched, Transition::Applied(_)),
            "{dispatched:?}"
        );
        let after = rig.backend.call(&new.call_id).await?.ok_or("no record")?;
        read.push((before.collect, after.collect));
    }

    assert_eq!(
        read,
        vec![
            (None, Some(CollectRule::All)),
            (None, Some(CollectRule::FirstOk)),
            (
                None,
                Some(CollectRule::Quorum(NonZeroU32::new(2).ok_or("two votes")?))
            ),
        ]
    );
    Ok(())
}

#[tokio::test]
async fn the_branches_of_a_broadcast_record_are_in_the_order_the_dispatch_named_their_groups()
-> Result<(), BoxError> {
    branches_are_read_back_in_dispatch_order(&["us", "ap", "eu"]).await
}

#[tokio::test]
async fn the_branches_of_a_broadcast_whose_names_sort_differently_by_byte_and_by_collation_are_read_in_dispatch_order()
-> Result<(), BoxError> {
    branches_are_read_back_in_dispatch_order(&["a_b", "a-b", "a.b", "a0b", "b-a", "a1"]).await
}

async fn branches_are_read_back_in_dispatch_order(names: &[&str]) -> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let new = broadcast()?;
    rig.backend.admit(new.clone()).await?;

    rig.backend
        .dispatch(&new.call_id, to_groups(names, CollectRule::All)?)
        .await?;

    let record = rig.backend.call(&new.call_id).await?.ok_or("no record")?;
    let branches: Vec<Branch> = record
        .branches
        .iter()
        .map(|branch| branch.branch.clone())
        .collect();
    assert_eq!(
        branches,
        names
            .iter()
            .map(|name| Ok(Branch::Group(name.parse::<GroupName>()?)))
            .collect::<Result<Vec<_>, BoxError>>()?
    );
    Ok(())
}
