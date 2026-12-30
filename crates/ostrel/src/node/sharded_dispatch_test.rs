//! A dispatch through the core over a sharded Backend whose shards are not all up: the groups a node reads are
//! those of the home shard, plus the running counts of the shards that answer.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use ostrel_backend::conformance::FaultyBackend;
use ostrel_backend::types::{Admission, GroupLimits, NewCall, Registration};
use ostrel_backend::{
    Backend, Clock, ManualClock, ShardCount, ShardIndex, ShardedBackend, SlotMap,
};
use ostrel_backend_memory::MemoryBackend;
use ostrel_core::admission::AdmittedCall;
use ostrel_core::dispatch::group_selection::{GroupDraw, GroupSelection};
use ostrel_core::dispatch::{DispatchPlan, DispatchableCall, Dispatched, Dispatcher};
use ostrel_core::node_clock::NodeClock;
use ostrel_gateway_proto::identifiers::{CallId, OpId, RegId, Slot};
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_gateway_proto::ostrel::{Delivery, Dispatch};
use ostrel_proto::ostrel::internal::v1::{CallRecordInit, PolicySnapshot};
use ostrel_values::{NodeId, Ts};

use crate::dev::settings::DevSettings;

type Shard = FaultyBackend<MemoryBackend>;

const SHARDS: u16 = 4;
const START: i64 = 1_800_000_000_000_000;
const OP: &str = "acme.orders.v1.Orders/Create";

fn op() -> OpId {
    OP.parse().expect("an op id")
}

fn registration(group: &str) -> Registration {
    Registration {
        reg_id: RegId::generate(),
        client_id: "client-a".to_owned(),
        session_id: ostrel_backend::types::SessionId::try_from(format!("session-{group}"))
            .expect("a session id"),
        node_id: NodeId::generate(),
        group: group.parse().expect("a group name"),
        ops: vec![op()],
        capacity: 3,
        labels: BTreeMap::new(),
        lease_ttl: Duration::from_secs(30),
        sdk: None,
    }
}

fn new_call(slot: Slot) -> NewCall {
    let call_id = CallId::generate().with_slot(slot);
    NewCall {
        forwarded_token: None,
        call_id,
        op: op(),
        record: CallRecordInit {
            call_id: call_id.to_string(),
            op_id: OP.to_owned(),
            contract: op().package().to_string(),
            revision: 1,
            content_hash: "sha256:0000000000000000000000000000000000000000000000000000000000000001"
                .to_owned(),
            exchange_pattern: ExchangePattern::RequestResponse.into(),
            policy: Some(PolicySnapshot {
                dispatch: Dispatch::Unicast.into(),
                delivery: Delivery::AtMostOnce.into(),
                timeout_ms: 30_000,
                result_retention_ms: 60_000,
                ..PolicySnapshot::default()
            }),
            request: b"request".to_vec(),
            ..CallRecordInit::default()
        },
        timeout: Duration::from_secs(30),
        dispatch_grace: Duration::from_secs(5),
        dedup: None,
        quotas: Vec::new(),
        span_id: ostrel_backend::types::SpanId::try_from([1; 8]).expect("a span id"),
    }
}

fn admitted(call: &NewCall, at: Ts) -> AdmittedCall {
    AdmittedCall {
        prefer: None,
        plan: DispatchPlan::Unicast,
        call_id: call.call_id,
        op: call.op.clone(),
        revision: 1,
        admitted_at: at,
        deadline: Ts::try_from(at.unix_micros() + 30_000_000).expect("an instant"),
        effective_timeout: Duration::from_secs(30),
        effective_wait_for_responder: Duration::ZERO,
        effective_max_attempts: 1,
        effective_attempt_timeout: None,
        attached: false,
        deprecated: false,
        selection: GroupSelection::Any,
        group_limits: GroupLimits::default(),
        exchange_pattern: ExchangePattern::RequestResponse,
        up_window: None,
        up_judge: None,
        log_trace: None,
        tenant: String::new(),
        encrypt_payloads: false,
    }
}

#[tokio::test]
async fn a_call_is_dispatched_to_a_group_while_a_shard_that_is_not_the_home_is_down() {
    let map = SlotMap::new(ShardCount::new(SHARDS).unwrap());
    let clock = Arc::new(ManualClock::new(Ts::try_from(START).expect("an instant")));
    let shards: Vec<Shard> = (0..SHARDS)
        .map(|_| FaultyBackend::new(MemoryBackend::new(Arc::clone(&clock) as Arc<dyn Clock>)))
        .collect();
    let router = ShardedBackend::new(map.clone(), shards).unwrap();
    let home = map.home_shard();
    let down = map
        .shards()
        .find(|shard| *shard != home)
        .expect("a shard that is not the home");
    let on_an_up_shard = map
        .shards()
        .find(|shard| *shard != home && *shard != down)
        .expect("an up shard that is not the home");
    router
        .register(registration("workers"))
        .await
        .expect("the registration is accepted");
    let slot = Slot::new(map.slots_of(on_an_up_shard).unwrap().start).unwrap();
    let call = new_call(slot);
    let admission = router.admit(call.clone()).await.unwrap();
    assert!(matches!(admission, Admission::Admitted { .. }));
    router
        .shard(ShardIndex::new(down.get()))
        .unwrap()
        .faults()
        .make_unavailable(u32::MAX);
    let node_clock = NodeClock::sync(Arc::clone(&clock) as Arc<dyn Clock>, &router)
        .await
        .expect("the home shard answers the time");
    let dispatcher = Dispatcher::new(
        &router,
        &node_clock,
        NodeId::generate(),
        &DevSettings::built_in().config.housekeeping,
        GroupDraw::UNIFORM,
    );
    let dispatchable = DispatchableCall::admitted(&admitted(&call, clock.now())).unwrap();

    let dispatched = dispatcher.dispatch(&dispatchable).await.unwrap();

    assert!(
        matches!(&dispatched, Dispatched::Queued { group, .. } if group.as_str() == "workers"),
        "the call is queued for the group the home shard lists, got {dispatched:?}"
    );
}
