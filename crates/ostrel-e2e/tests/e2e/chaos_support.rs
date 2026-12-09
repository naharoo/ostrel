//! What the chaos scenarios share.

use ostrel_e2e::chaos::{REPLAY_VAR, seed_of_case};
use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::wait::{GRACE, until};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::gateway::v1::CallState as WireState;
use ostrel_sdk::Call;

use crate::quotas::CALL_TIMEOUT;
use crate::support::{Test, move_call, recorded};

/// The seed case number `case` of a family runs with: its committed seed, or the one the person replaying names.
pub(crate) fn committed_seed(
    case: usize,
    committed: &[u64],
) -> Result<u64, Box<dyn std::error::Error>> {
    let replay = std::env::var(REPLAY_VAR).ok();
    match replay.as_deref() {
        Some(_) => Ok(seed_of_case(case, replay.as_deref())?),
        None => Ok(*committed
            .get(case)
            .ok_or("the case has no committed seed")?),
    }
}

/// Answers once the call is completed in the Backend, as the node reads it.
pub(crate) async fn until_completed(cluster: &Cluster, node: usize, call_id: CallId) -> Test {
    until("the call completed in the Backend", GRACE, || async {
        let status = recorded(cluster, node, call_id).await.ok()?;
        (status.state() == WireState::Completed).then_some(())
    })
    .await?;
    Ok(())
}

/// Kills the node `victim` of the cluster.
pub(crate) async fn kill_node(cluster: &mut Cluster, victim: usize) -> Test {
    cluster
        .nodes
        .get_mut(victim)
        .ok_or("the victim is no node")?
        .kill()
        .await?;
    Ok(())
}

/// A call of the quota-bound op that its responder holds at the gate `held`.
pub(crate) fn held_call(tag: &str) -> Result<Call, Box<dyn std::error::Error>> {
    move_call(&Behaviour::Gate("held".to_owned()), tag, CALL_TIMEOUT)
}
