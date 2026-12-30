//! Nodes and processes that die under calls.

use std::time::Duration;

use ostrel_e2e::proxy::Proxy;
use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_e2e::warehouse::{Behaviour, invoice_number};

use crate::support::{Test, accepted, cluster_serving_contracts, invoice_of, issue_call};

const LONG_CALL_TIMEOUT: Duration = ostrel_e2e::wait::CALL_TIMEOUT_NO_DELAY_REACHES;
const CALL_TIMEOUT: Duration = ostrel_e2e::wait::CALL_TIMEOUT_NO_DELAY_REACHES;

#[tokio::test(flavor = "multi_thread")]
async fn the_nodes_of_both_the_caller_and_the_responder_die_and_a_third_node_carries_the_one_result()
-> Test {
    let mut cluster = cluster_serving_contracts(3).await?;
    let in_front_of_caller = Proxy::start(vec![cluster.data_address(0)]).await?;
    let in_front_of_responder = Proxy::start(vec![cluster.data_address(1)]).await?;
    let mut responder = cluster.responder_at(&in_front_of_responder.endpoint(), "warehouse", 4)?;
    let caller = cluster.client_of(&in_front_of_caller.endpoint()).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("o-chaos-1");
    let handle = accepted(&caller, issue_call(&order, LONG_CALL_TIMEOUT)?).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;

    cluster.nodes[0].kill().await?;
    cluster.nodes[1].kill().await?;
    in_front_of_caller.point_at(vec![cluster.data_address(2)]);
    in_front_of_responder.point_at(vec![cluster.data_address(2)]);
    responder.release("held").await?;
    let completion = bounded("the result", GRACE * 3, handle.result()).await?;

    assert_eq!(invoice_of(completion)?, invoice_number(&order));
    responder.exactly(&format!("started {order}"), 1).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_responder_that_resumed_on_another_node_is_given_the_calls_made_after_it_resumed() -> Test
{
    let mut cluster = cluster_serving_contracts(3).await?;
    let in_front_of_responder = Proxy::start(vec![cluster.data_address(1)]).await?;
    let responder = cluster.responder_at(&in_front_of_responder.endpoint(), "warehouse", 4)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;

    cluster.nodes[1].kill().await?;
    in_front_of_responder.point_at(vec![cluster.data_address(2)]);
    cluster.until_serving(&caller).await?;

    let completion = caller.call(issue_call("after-resume", CALL_TIMEOUT)?).await;
    assert_eq!(invoice_of(completion)?, invoice_number("after-resume"));
    responder.exactly("started after-resume", 1).await?;
    Ok(())
}

mod no_call_is_lost {
    //! An idempotent `AT_LEAST_ONCE` call ends `OK` for its caller before its deadline whatever a seeded schedule
    //! kills or drops at a seeded point of its life, and the responder runs it as many times as the schedule
    //! implies. A seed chooses the point and the victim, and each point is a condition the scenario observed; real
    //! time chooses nothing: the deadlines are out of reach and only the manual clock crosses them.
    //!
    //! Recovery that waits for a poll waits for the nodes' `poll_interval`, which runs on the node's clock like every
    //! other wait, so a scenario that needs the poll moves the clock by it while the waiting loop sleeps.

    use std::time::Duration;

    use ostrel_contract_fixtures::example_contract::{Orders, pb};
    use ostrel_e2e::chaos::Chaos;
    use ostrel_e2e::cluster::{Cluster, ClusterOptions};
    use ostrel_e2e::interference::Interventions;
    use ostrel_e2e::node::Node;
    use ostrel_e2e::node_config::Timing;
    use ostrel_e2e::proxy::Proxy;
    use ostrel_e2e::responder_process::ResponderProcess;
    use ostrel_e2e::session_fence::Dead;
    use ostrel_e2e::wait::{GRACE, bounded};
    use ostrel_e2e::warehouse::Behaviour;
    use ostrel_gateway_proto::ostrel::gateway::v1::{
        Executed as WireExecuted, OutcomeCode as WireCode,
    };
    use ostrel_sdk::{CallHandle, Client, Completion, Executed, OutcomeCode};
    use prost::Message as _;

    use crate::chaos_support::{seed_case, seeded_schedule};
    use crate::support::{
        LONGEST_CALL, Test, accepted, cluster_with, create_call, on_a_manual_clock, outcome_of,
        recorded, triple, with_tokens_out_of_reach_of_the_clock,
    };

    /// How long a call may be admitted and not dispatched before the watchdog of a surviving node dispatches it.
    pub(super) const DISPATCH_GRACE: Duration = Duration::from_mins(5);
    /// A keepalive makes the node read the call again, so that a keepalive within a scenario's bound would recover a
    /// dropped notification beside the poll: out of reach, only the poll does.
    const KEEPALIVE_OUT_OF_REACH: Duration = ostrel_e2e::wait::CALL_TIMEOUT_NO_DELAY_REACHES;
    pub(super) const NODES: usize = 3;

    /// The shared seeds, and one seed for each victim of a point where the victim's role differs: the caller's
    /// node, the responder's node and a bystander of a dispatched call, and of a running attempt killed with
    /// either fault.
    const LOST_CALL_SEEDS: [u64; 12] = [1, 2, 3, 4, 5, 6, 7, 23, 25, 40, 14, 22];

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum Point {
        AdmittedNotDispatched,
        DispatchedNotClaimed,
        ClaimedAndRunning,
        ResultWrittenAndItsNotificationDropped,
    }

    const POINTS: [Point; 4] = [
        Point::AdmittedNotDispatched,
        Point::DispatchedNotClaimed,
        Point::ClaimedAndRunning,
        Point::ResultWrittenAndItsNotificationDropped,
    ];

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum Fault {
        NodeKill,
        ResponderKill,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) struct Schedule {
        pub point: Point,
        pub victim: usize,
        pub fault: Fault,
    }

    pub(super) fn schedule_of(chaos: &mut Chaos) -> Schedule {
        let point = chaos.at_which_of("point", POINTS);
        let victim = chaos.which_of("victim", [0_usize, 1, 2]);
        let fault = chaos.which_of("fault", [Fault::NodeKill, Fault::ResponderKill]);
        Schedule {
            point,
            victim,
            fault: if point == Point::ClaimedAndRunning {
                fault
            } else {
                Fault::NodeKill
            },
        }
    }

    impl Schedule {
        /// The node the caller is connected to: the victim where the point is a fault of the node it admits
        /// through, node 0 otherwise.
        fn caller_node(&self) -> usize {
            match self.point {
                Point::AdmittedNotDispatched | Point::ResultWrittenAndItsNotificationDropped => {
                    self.victim
                }
                Point::DispatchedNotClaimed | Point::ClaimedAndRunning => 0,
            }
        }

        fn responder_node(&self) -> usize {
            (self.caller_node() + 1) % NODES
        }
    }

    pub(super) fn survivor_of(victim: usize) -> usize {
        (victim + 1) % NODES
    }

    pub(super) fn options() -> ClusterOptions {
        let mut manual = on_a_manual_clock(NODES);
        manual.extra.interference = true;
        with_tokens_out_of_reach_of_the_clock(ClusterOptions {
            timing: Timing {
                dispatch_grace: DISPATCH_GRACE,
                invoke_keepalive_interval: KEEPALIVE_OUT_OF_REACH,
                ..manual.timing
            },
            ..manual
        })
    }

    pub(super) async fn ended_ok(handle: CallHandle, order: &str, cluster: &Cluster) -> Test {
        let call_id = handle.call_id();
        let completion = bounded("the call ending", GRACE * 3, handle.result()).await?;
        answered_ok(completion, call_id, order, cluster).await
    }

    /// The longest an idle party's poll waits while its call's notifications are delivered, which is the cap the
    /// poll doubles up to.
    const LONGEST_IDLE_POLL: Duration = Duration::from_secs(30);

    /// [`ended_ok`] for a call whose caller reads it again only when the poll wait of its stream ends, which on
    /// the manual clock is when the clock has been moved by what that wait is while that stream sleeps. The wait
    /// is a poll interval doubled by each read that found nothing, up to [`LONGEST_IDLE_POLL`], so the clock is
    /// moved one poll interval at a time, each move read by every node, until the stream no longer sleeps on its
    /// wait: it wakes, reads the call, which has its result, and answers. A stream that answered without a wait
    /// needs no move, and a stream that still sleeps after the longest wait fails the scenario.
    pub(super) async fn ended_ok_by_the_poll(
        handle: CallHandle,
        order: &str,
        cluster: &Cluster,
        node: usize,
    ) -> Test {
        let stream = ostrel_core::armed_waits::instance_label(
            ostrel_core::armed_waits::ATTACHMENT_POLL_LABEL,
            &handle.call_id(),
        );
        let mut ended = std::pin::pin!(ended_ok(handle, order, cluster));
        tokio::select! {
            biased;
            done = &mut ended => return done,
            asleep = cluster.until_asleep(node, &stream) => asleep?,
        };
        let step = cluster.poll_interval();
        let moves = LONGEST_IDLE_POLL.max(step).as_millis() / step.as_millis().max(1) + 1;
        for _ in 0..moves {
            cluster.advance_clock(step).await?;
            if cluster.instances_sleeping(node, &stream).await? != [true] {
                return ended.await;
            }
        }
        Err(format!(
            "the poll of the stream still sleeps after the clock moved by {moves} poll intervals, which is more than the longest wait of an idle poll"
        )
        .into())
    }

    pub(super) async fn answered_ok(
        completion: Completion,
        call_id: ostrel_gateway_proto::identifiers::CallId,
        order: &str,
        cluster: &Cluster,
    ) -> Test {
        let Completion::Response(payload) = completion else {
            return Err(format!("the call was expected to answer: {completion:?}").into());
        };
        assert_eq!(
            pb::CreateOrderResponse::decode(payload.as_slice())?.order_id,
            order
        );
        let alive = (0..NODES)
            .find(|node| cluster.nodes.get(*node).and_then(Node::pid).is_some())
            .ok_or("no node is left")?;
        let status = recorded(cluster, alive, call_id).await?;
        assert_eq!(
            triple(outcome_of(&status)?),
            (WireCode::Ok, WireExecuted::Yes, "")
        );
        Ok(())
    }

    async fn run(case: usize) -> Test {
        let (schedule, chaos) = seeded_schedule(case, &LOST_CALL_SEEDS, schedule_of)?;
        Box::pin(play(schedule))
            .await
            .map_err(|failed| format!("{failed}; {} => {schedule:?}", chaos.schedule()).into())
    }

    /// Everything one schedule plays on.
    struct World {
        schedule: Schedule,
        cluster: Cluster,
        interventions: Interventions,
        caller: Client,
        caller_front: Proxy,
        responder_front: Proxy,
        responder: ResponderProcess,
        order_a: String,
        order_b: String,
    }

    impl World {
        async fn start(schedule: Schedule) -> Result<Self, Box<dyn std::error::Error>> {
            let cluster = cluster_with(options()).await?;
            let interventions = Interventions::in_dir(cluster.dir().to_path_buf());
            let caller_front =
                Proxy::start(vec![cluster.data_address(schedule.caller_node())]).await?;
            let responder_front =
                Proxy::start(vec![cluster.data_address(schedule.responder_node())]).await?;
            let credits = if schedule.point == Point::DispatchedNotClaimed {
                1
            } else {
                4
            };
            let responder =
                cluster.responder_at(&responder_front.endpoint(), "warehouse", credits)?;
            let caller = cluster.client_of(&caller_front.endpoint()).await?;
            responder.until_ready(GRACE).await?;
            Ok(Self {
                schedule,
                cluster,
                interventions,
                caller,
                caller_front,
                responder_front,
                responder,
                order_a: Behaviour::Gate("held".to_owned()).order_id("chaos-a"),
                order_b: Behaviour::Gate("held".to_owned()).order_id("chaos-b"),
            })
        }

        fn started(order: &str) -> String {
            format!("started {order}")
        }

        fn victim_launch(&self) -> Result<String, Box<dyn std::error::Error>> {
            Ok(self
                .cluster
                .nodes
                .get(self.schedule.victim)
                .map(|node| node.launch_token().to_owned())
                .ok_or("the victim is no node")?)
        }

        /// Kills the victim, points both proxies that front it at a survivor, and replaces the caller, if its
        /// connection was the victim's, by a client connected after the re-point as the same registered client:
        /// the proxy ends the old connection when it notices the node's death, so a new call started on the old
        /// client can be handed to a connection that is being torn down and is lost unwritten.
        async fn kill_victim(&mut self) -> Test {
            let victim = self.schedule.victim;
            self.cluster
                .nodes
                .get_mut(victim)
                .ok_or("the victim is no node")?
                .kill()
                .await?;
            let survivor = vec![self.cluster.data_address(survivor_of(victim))];
            if self.schedule.caller_node() == victim {
                self.caller_front.point_at(survivor.clone());
            }
            if self.schedule.responder_node() == victim {
                self.responder_front.point_at(survivor);
            }
            if self.schedule.caller_node() == victim {
                self.caller = self
                    .cluster
                    .client_of(&self.caller_front.endpoint())
                    .await?;
            }
            Ok(())
        }

        async fn both_running(
            &self,
        ) -> Result<(CallHandle, CallHandle), Box<dyn std::error::Error>> {
            let a = accepted(&self.caller, create_call(&self.order_a, LONGEST_CALL)?).await?;
            let b = accepted(&self.caller, create_call(&self.order_b, LONGEST_CALL)?).await?;
            self.responder
                .event(
                    "the first call starting",
                    &Self::started(&self.order_a),
                    GRACE,
                )
                .await?;
            self.responder
                .event(
                    "the second call starting",
                    &Self::started(&self.order_b),
                    GRACE,
                )
                .await?;
            Ok((a, b))
        }

        async fn both_end_ok_by_the_poll(&self, a: CallHandle, b: CallHandle) -> Test {
            let node = self.schedule.caller_node();
            ended_ok_by_the_poll(a, &self.order_a, &self.cluster, node).await?;
            ended_ok_by_the_poll(b, &self.order_b, &self.cluster, node).await
        }

        async fn both_end_ok(&self, a: Option<CallHandle>, b: CallHandle) -> Test {
            if let Some(a) = a {
                ended_ok(a, &self.order_a, &self.cluster).await?;
            }
            ended_ok(b, &self.order_b, &self.cluster).await
        }

        /// A call admitted by the victim whose dispatch it holds, a node that dies before it is dispatched, and
        /// the watchdog of a survivor that dispatches it once the dispatch grace has passed on the manual clock.
        async fn admitted_and_not_dispatched(&mut self) -> Test {
            let bystander = self.cluster.client(self.schedule.responder_node()).await?;
            let b = accepted(&bystander, create_call(&self.order_b, LONGEST_CALL)?).await?;
            self.responder
                .event(
                    "the bystander starting",
                    &Self::started(&self.order_b),
                    GRACE,
                )
                .await?;
            let launch = self.victim_launch()?;
            self.interventions.hold(&launch, "dispatch")?;
            let call = create_call(&self.order_a, LONGEST_CALL)?;
            let caller = self.caller.clone();
            let (repointed, node_replaced) = tokio::sync::oneshot::channel::<Client>();
            let waiting = tokio::spawn(async move {
                let Err(failure) = caller.start(call.clone()).await else {
                    return Err("the call was accepted although its dispatch was held".to_owned());
                };
                if (failure.code(), failure.executed())
                    != (OutcomeCode::Unavailable, Executed::Unknown)
                {
                    return Err(format!(
                        "the first start did not end unavailable: {failure:?}"
                    ));
                }
                let reconnected = node_replaced.await.map_err(|gone| gone.to_string())?;
                let handle = accepted(&reconnected, call)
                    .await
                    .map_err(|refused| refused.to_string())?;
                let call_id = handle.call_id();
                Ok((call_id, handle.result().await))
            });
            self.interventions
                .until_acknowledged(&launch, "held dispatch")
                .await?;
            self.kill_victim().await?;
            repointed
                .send(self.caller.clone())
                .map_err(|_unreceived| "the caller was gone")?;
            self.cluster
                .advance_clock_renewing(DISPATCH_GRACE + Duration::from_secs(1), Orders::CREATE, 1)
                .await?;
            self.responder
                .event(
                    "the held call starting",
                    &Self::started(&self.order_a),
                    GRACE,
                )
                .await?;
            self.responder.release("held").await?;
            let (call_id, completion) = bounded("the held call ending", GRACE * 3, waiting)
                .await??
                .map_err(Box::<dyn std::error::Error>::from)?;
            answered_ok(completion, call_id, &self.order_a, &self.cluster).await?;
            ended_ok(b, &self.order_b, &self.cluster).await?;
            self.responder
                .exactly(&Self::started(&self.order_a), 1)
                .await?;
            self.responder
                .exactly(&Self::started(&self.order_b), 1)
                .await?;
            Ok(())
        }

        /// Two calls dispatched and queued behind a call that holds the only credit, a node that dies, and the
        /// credit freed afterwards.
        async fn dispatched_and_not_claimed(&mut self) -> Test {
            let blocker = Behaviour::Gate("blocker".to_owned()).order_id("chaos-blocker");
            let blocking = accepted(&self.caller, create_call(&blocker, LONGEST_CALL)?).await?;
            self.responder
                .event("the blocker starting", &Self::started(&blocker), GRACE)
                .await?;
            let a = accepted(&self.caller, create_call(&self.order_a, LONGEST_CALL)?).await?;
            let b = accepted(&self.caller, create_call(&self.order_b, LONGEST_CALL)?).await?;
            self.kill_victim().await?;
            self.responder.release("held").await?;
            self.responder.release("blocker").await?;
            ended_ok(blocking, &blocker, &self.cluster).await?;
            self.both_end_ok(Some(a), b).await?;
            self.responder
                .exactly(&Self::started(&self.order_a), 1)
                .await?;
            self.responder
                .exactly(&Self::started(&self.order_b), 1)
                .await?;
            Ok(())
        }

        /// Two running attempts, and either the node that dies (the responder resumes through another and the
        /// attempts run on) or the responder that does (its attempts are redelivered to a standby once their
        /// leases end on the manual clock).
        async fn claimed_and_running(&mut self) -> Test {
            let (a, b) = self.both_running().await?;
            let (started_a, started_b) =
                (Self::started(&self.order_a), Self::started(&self.order_b));
            match self.schedule.fault {
                Fault::NodeKill => {
                    self.kill_victim().await?;
                    self.responder.release("held").await?;
                    self.both_end_ok(Some(a), b).await?;
                    self.responder.exactly(&started_a, 1).await?;
                    self.responder.exactly(&started_b, 1).await?;
                    Ok(())
                }
                Fault::ResponderKill => {
                    let session = self
                        .cluster
                        .session_serving(Orders::CREATE, "warehouse")
                        .await?;
                    let mut standby = self.cluster.responder_at(
                        &self.responder_front.endpoint(),
                        "warehouse",
                        4,
                    )?;
                    standby.until_ready(GRACE).await?;
                    let killed = self
                        .cluster
                        .kill_responder(&mut self.responder, None, &session)
                        .await?;
                    let (call_a, call_b) = (a.call_id().to_string(), b.call_id().to_string());
                    self.cluster
                        .advance_clock_past_the_lease(
                            Orders::CREATE,
                            1,
                            &[Dead::new(&killed, &call_a), Dead::new(&killed, &call_b)],
                        )
                        .await?;
                    standby
                        .event("the redelivered first call", &started_a, GRACE)
                        .await?;
                    standby
                        .event("the redelivered second call", &started_b, GRACE)
                        .await?;
                    standby.release("held").await?;
                    self.both_end_ok(Some(a), b).await?;
                    for started in [&started_a, &started_b] {
                        self.responder.exactly(started, 1).await?;
                        standby.exactly(started, 1).await?;
                    }
                    Ok(())
                }
            }
        }

        /// Two running attempts that answer while the caller's node is told of nothing: the callers find the
        /// results at their next poll.
        async fn result_written_and_its_notification_dropped(&mut self) -> Test {
            let (a, b) = self.both_running().await?;
            let launch = self.victim_launch()?;
            self.interventions
                .drop_notifications(&launch, "CallChanged")?;
            self.responder.release("held").await?;
            self.interventions
                .until_acknowledged(&launch, "dropped CallChanged")
                .await?;
            self.both_end_ok_by_the_poll(a, b).await?;
            self.responder
                .exactly(&Self::started(&self.order_a), 1)
                .await?;
            self.responder
                .exactly(&Self::started(&self.order_b), 1)
                .await?;
            Ok(())
        }
    }

    async fn play(schedule: Schedule) -> Test {
        let mut world = World::start(schedule).await?;
        match schedule.point {
            Point::AdmittedNotDispatched => world.admitted_and_not_dispatched().await,
            Point::DispatchedNotClaimed => world.dispatched_and_not_claimed().await,
            Point::ClaimedAndRunning => world.claimed_and_running().await,
            Point::ResultWrittenAndItsNotificationDropped => {
                world.result_written_and_its_notification_dropped().await
            }
        }
    }

    macro_rules! case {
        ($name:ident, $index:expr, $seed:expr) => {
            seed_case!(LOST_CALL_SEEDS, $name, $index, $seed, run);
        };
    }

    case!(seed_1, 0, 1);
    case!(seed_2, 1, 2);
    case!(seed_3, 2, 3);
    case!(seed_4, 3, 4);
    case!(seed_5, 4, 5);
    case!(seed_6, 5, 6);
    case!(seed_7, 6, 7);
    case!(seed_23, 7, 23);
    case!(seed_25, 8, 25);
    case!(seed_40, 9, 40);
    case!(seed_14, 10, 14);
    case!(seed_22, 11, 22);

    #[test]
    fn the_committed_seeds_hit_every_point_every_victim_and_both_faults_of_a_running_attempt() {
        let schedules: Vec<Schedule> = LOST_CALL_SEEDS
            .iter()
            .map(|seed| schedule_of(&mut Chaos::seeded(*seed)))
            .collect();

        for point in POINTS {
            assert!(schedules.iter().any(|s| s.point == point), "{point:?}");
        }
        for victim in 0..NODES {
            assert!(
                schedules.iter().any(|s| s.victim == victim),
                "node {victim}"
            );
        }
        for fault in [Fault::NodeKill, Fault::ResponderKill] {
            assert!(
                schedules
                    .iter()
                    .any(|s| s.point == Point::ClaimedAndRunning && s.fault == fault),
                "{fault:?} of a running attempt"
            );
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Role {
        CallersNode,
        RespondersNode,
        Bystander,
    }

    impl Schedule {
        fn role_of_the_victim(&self) -> Role {
            if self.victim == self.caller_node() {
                Role::CallersNode
            } else if self.victim == self.responder_node() {
                Role::RespondersNode
            } else {
                Role::Bystander
            }
        }
    }

    #[test]
    fn the_committed_seeds_hit_every_role_of_the_victim_at_the_points_where_it_differs() {
        let schedules: Vec<Schedule> = LOST_CALL_SEEDS
            .iter()
            .map(|seed| schedule_of(&mut Chaos::seeded(*seed)))
            .collect();
        for point in [Point::DispatchedNotClaimed, Point::ClaimedAndRunning] {
            for role in [Role::CallersNode, Role::RespondersNode, Role::Bystander] {
                assert!(
                    schedules
                        .iter()
                        .any(|s| s.point == point && s.role_of_the_victim() == role),
                    "{point:?} with the victim {role:?}"
                );
            }
        }
        for role in [Role::CallersNode, Role::RespondersNode, Role::Bystander] {
            for fault in [Fault::NodeKill, Fault::ResponderKill] {
                assert!(
                    schedules.iter().any(|s| s.point == Point::ClaimedAndRunning
                        && s.role_of_the_victim() == role
                        && s.fault == fault),
                    "a running attempt with {fault:?} and the victim {role:?}"
                );
            }
        }
    }
}

mod no_second_execution {
    //! A duplicate of a call, with the same idempotency key, sent through a seeded node at a seeded observed point
    //! of the first call's life, attaches to the call in flight and never starts a second execution: both callers
    //! get the one result, and the responders' call logs hold the executions the schedule implies, which are never
    //! in flight at once because a responder that ran the first is dead before another runs it again.

    use std::time::Duration;

    use ostrel_backend::types::ExpiryKind;
    use ostrel_contract_fixtures::example_contract::Orders;
    use ostrel_e2e::chaos::{Chaos, SEEDS};
    use ostrel_e2e::cluster::Cluster;
    use ostrel_e2e::interference::Interventions;
    use ostrel_e2e::node_config::Timing;
    use ostrel_e2e::proxy::Proxy;
    use ostrel_e2e::responder_process::ResponderProcess;
    use ostrel_e2e::session_fence::Dead;
    use ostrel_e2e::wait::{GRACE, bounded, until};
    use ostrel_e2e::warehouse::Behaviour;
    use ostrel_gateway_proto::ostrel::gateway::v1::{
        CallState as WireState, Executed as WireExecuted, OutcomeCode as WireCode,
    };
    use ostrel_sdk::{Call, CancelReason, Client, Executed, OutcomeCode};

    use super::no_call_is_lost::{
        DISPATCH_GRACE, NODES, answered_ok, ended_ok, ended_ok_by_the_poll, options, survivor_of,
    };
    use crate::chaos_support::{seed_case, seeded_schedule};
    use crate::support::{
        LONGEST_CALL, Test, accepted, cluster_with, create_call, outcome_of, recorded, triple,
        until_call_watched, until_call_watched_by,
    };

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum Point {
        AdmittedNotDispatched,
        Running,
        ResponderKilled,
        AdmittingNodeKilled,
        ResultWrittenAndItsNotificationDropped,
        /// The first call is cancelled and its handler ignores the cancel, with no stop grace set: the key stays
        /// taken while the attempt lease holds.
        CancelledAndIgnored,
    }

    /// Far past any stop grace a cluster could set, and short of the attempt lease: the clock moves without the
    /// node renewing the lease of the handler that ignores the cancel, so a jump that reaches it makes the
    /// responder lost, and the pending cancel final and the key free, as it must.
    const FAR_PAST_ANY_GRACE: Duration = Duration::from_mins(10);
    const _: () = assert!(FAR_PAST_ANY_GRACE.as_secs() < crate::support::LEASE_TTL.as_secs());

    /// One seed for each point, each with the duplicate sent through another node than the one that admitted the
    /// first call, and together every admitting node and every node of the duplicate.
    const PLAIN_SEEDS: [u64; 6] = [1, 8, 17, 2, 18, 5];

    const POINTS: [Point; 6] = [
        Point::AdmittedNotDispatched,
        Point::Running,
        Point::ResponderKilled,
        Point::AdmittingNodeKilled,
        Point::ResultWrittenAndItsNotificationDropped,
        Point::CancelledAndIgnored,
    ];

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) struct Schedule {
        pub point: Point,
        pub first_node: usize,
        pub duplicate_node: usize,
    }

    pub(super) fn schedule_of(chaos: &mut Chaos) -> Schedule {
        let first_node = chaos.which_of("admitting node", [0_usize, 1, 2]);
        let duplicate_node = chaos.which_of("duplicate node", [0_usize, 1, 2]);
        let point = chaos.at_which_of("point", POINTS);
        Schedule {
            point,
            first_node,
            duplicate_node,
        }
    }

    impl Schedule {
        fn responder_node(&self) -> usize {
            (self.first_node + 1) % NODES
        }

        /// The node the duplicate is sent through: the seeded one, or a survivor where it is dead by then.
        fn duplicate_through(&self) -> usize {
            let dead = matches!(self.point, Point::AdmittingNodeKilled);
            if dead && self.duplicate_node == self.first_node {
                survivor_of(self.first_node)
            } else {
                self.duplicate_node
            }
        }
    }

    async fn run(case: usize) -> Test {
        let (schedule, chaos) = seeded_schedule(case, &PLAIN_SEEDS, schedule_of)?;
        Box::pin(play(schedule))
            .await
            .map_err(|failed| format!("{failed}; {} => {schedule:?}", chaos.schedule()).into())
    }

    /// Everything one schedule plays on.
    struct Scene {
        schedule: Schedule,
        cluster: Cluster,
        interventions: Interventions,
        caller_front: Proxy,
        duplicate_front: Proxy,
        responder_front: Proxy,
        responder: ResponderProcess,
        caller: Client,
        duplicator: Client,
        order: String,
        started: String,
    }

    async fn play(schedule: Schedule) -> Test {
        let cluster = cluster_with(options()).await?;
        let interventions = Interventions::in_dir(cluster.dir().to_path_buf());
        let caller_front = Proxy::start(vec![cluster.data_address(schedule.first_node)]).await?;
        let duplicate_front =
            Proxy::start(vec![cluster.data_address(schedule.duplicate_through())]).await?;
        let responder_front =
            Proxy::start(vec![cluster.data_address(schedule.responder_node())]).await?;
        let responder = cluster.responder_at(&responder_front.endpoint(), "warehouse", 4)?;
        let caller = cluster.client_of(&caller_front.endpoint()).await?;
        responder.until_ready(GRACE).await?;
        let duplicator = cluster.client_of(&duplicate_front.endpoint()).await?;
        let behaviour = match schedule.point {
            Point::CancelledAndIgnored => Behaviour::AfterCancelled("held".to_owned()),
            Point::AdmittedNotDispatched
            | Point::Running
            | Point::ResponderKilled
            | Point::AdmittingNodeKilled
            | Point::ResultWrittenAndItsNotificationDropped => Behaviour::Gate("held".to_owned()),
        };
        let order = behaviour.order_id("duplicated");
        let mut scene = Scene {
            schedule,
            cluster,
            interventions,
            caller_front,
            duplicate_front,
            responder_front,
            responder,
            caller,
            duplicator,
            started: format!("started {order}"),
            order,
        };
        match schedule.point {
            Point::AdmittedNotDispatched => scene.admitted_not_dispatched().await,
            Point::Running | Point::AdmittingNodeKilled => scene.running().await,
            Point::ResultWrittenAndItsNotificationDropped => scene.result_written().await,
            Point::ResponderKilled => scene.responder_killed().await,
            Point::CancelledAndIgnored => scene.cancelled_and_ignored().await,
        }?;
        scene.responder.exactly(&scene.started, 1).await?;
        Ok(())
    }

    impl Scene {
        fn call(&self) -> Result<Call, Box<dyn std::error::Error>> {
            create_call(&self.order, LONGEST_CALL)
        }

        fn admitting_launch(&self) -> Result<String, Box<dyn std::error::Error>> {
            Ok(self
                .cluster
                .nodes
                .get(self.schedule.first_node)
                .map(|node| node.launch_token().to_owned())
                .ok_or("the admitting node is no node")?)
        }

        /// Kills the admitting node, points the proxies that front it at a survivor, and replaces every client
        /// whose connection the kill broke by one connected after the re-point, as the same registered client: the
        /// proxy ends the old connection when it notices the node's death, so a new call started on the old client
        /// can be handed to a connection that is being torn down and is lost unwritten.
        async fn kill_admitting_node(&mut self) -> Test {
            let first = self.schedule.first_node;
            self.cluster
                .nodes
                .get_mut(first)
                .ok_or("no admitting node")?
                .kill()
                .await?;
            let survivor = vec![self.cluster.data_address(survivor_of(first))];
            self.caller_front.point_at(survivor.clone());
            self.caller = self
                .cluster
                .client_of(&self.caller_front.endpoint())
                .await?;
            if self.schedule.duplicate_through() == first {
                self.duplicate_front.point_at(survivor);
                self.duplicator = self
                    .cluster
                    .client_of(&self.duplicate_front.endpoint())
                    .await?;
            }
            Ok(())
        }

        /// The first call is admitted and its dispatch held by its node, the duplicate attaches, the node dies and
        /// a survivor's watchdog dispatches the call once the dispatch grace has passed on the manual clock.
        async fn admitted_not_dispatched(&mut self) -> Test {
            let launch = self.admitting_launch()?;
            self.interventions.hold(&launch, "dispatch")?;
            let first_call = self.call()?;
            let first_caller = self.caller.clone();
            let (repointed, node_replaced) = tokio::sync::oneshot::channel::<Client>();
            let first = tokio::spawn(async move {
                let failure = first_caller
                    .start(first_call.clone())
                    .await
                    .err()
                    .ok_or("the call was accepted although its dispatch was held")?;
                if (failure.code(), failure.executed())
                    != (OutcomeCode::Unavailable, Executed::Unknown)
                {
                    return Err(format!(
                        "the first start did not end unavailable: {failure:?}"
                    ));
                }
                let reconnected = node_replaced.await.map_err(|gone| gone.to_string())?;
                let handle = accepted(&reconnected, first_call)
                    .await
                    .map_err(|refused| refused.to_string())?;
                Ok::<_, String>((handle.call_id(), handle.result().await))
            });
            self.interventions
                .until_acknowledged(&launch, "held dispatch")
                .await?;
            let duplicate = accepted(&self.duplicator, self.call()?).await?;
            self.kill_admitting_node().await?;
            repointed
                .send(self.caller.clone())
                .map_err(|_unreceived| "the caller was gone")?;
            self.cluster
                .advance_clock_renewing(DISPATCH_GRACE + Duration::from_secs(1), Orders::CREATE, 1)
                .await?;
            self.responder
                .event("the call starting", &self.started, GRACE)
                .await?;
            self.responder.release("held").await?;
            let (first_id, completion) = bounded("the first call ending", GRACE * 3, first)
                .await??
                .map_err(Box::<dyn std::error::Error>::from)?;
            assert_eq!(duplicate.call_id(), first_id);
            answered_ok(completion, first_id, &self.order, &self.cluster).await?;
            ended_ok(duplicate, &self.order, &self.cluster).await
        }

        /// The first call runs, its admitting node perhaps dies, and the duplicate attaches to it.
        async fn running(&mut self) -> Test {
            let first = accepted(&self.caller, self.call()?).await?;
            self.responder
                .event("the first call starting", &self.started, GRACE)
                .await?;
            if self.schedule.point == Point::AdmittingNodeKilled {
                self.kill_admitting_node().await?;
            }
            let duplicate = accepted(&self.duplicator, self.call()?).await?;
            assert_eq!(duplicate.call_id(), first.call_id());
            self.responder.release("held").await?;
            ended_ok(first, &self.order, &self.cluster).await?;
            ended_ok(duplicate, &self.order, &self.cluster).await
        }

        /// The first call's result is written while its node is told of nothing, and the duplicate that comes
        /// once the call is completed in the Backend is answered the cached result.
        async fn result_written(&mut self) -> Test {
            let first = accepted(&self.caller, self.call()?).await?;
            self.responder
                .event("the first call starting", &self.started, GRACE)
                .await?;
            let launch = self.admitting_launch()?;
            self.interventions
                .drop_notifications(&launch, "CallChanged")?;
            self.responder.release("held").await?;
            self.interventions
                .until_acknowledged(&launch, "dropped CallChanged")
                .await?;
            let reader = survivor_of(self.schedule.first_node);
            until("the call completed in the Backend", GRACE, || async {
                let status = recorded(&self.cluster, reader, first.call_id())
                    .await
                    .ok()?;
                (status.state() == WireState::Completed).then_some(())
            })
            .await?;
            let duplicate = accepted(&self.duplicator, self.call()?).await?;
            assert_eq!(duplicate.call_id(), first.call_id());
            ended_ok(duplicate, &self.order, &self.cluster).await?;
            ended_ok_by_the_poll(first, &self.order, &self.cluster, self.schedule.first_node).await
        }

        /// The first call is cancelled and its handler ignores the cancel; with no stop grace the clock goes
        /// `FAR_PAST_ANY_GRACE` on and the duplicate still attaches to the call, which a marker call served afterwards
        /// shows it did before anything could start.
        async fn cancelled_and_ignored(&mut self) -> Test {
            let first = accepted(&self.caller, self.call()?).await?;
            self.responder
                .event("the first call starting", &self.started, GRACE)
                .await?;
            first
                .cancel(CancelReason::try_from("no longer wanted".to_owned())?)
                .await?;
            self.responder
                .event(
                    "the handler told of the cancel",
                    &format!("cancelled {}", self.order),
                    GRACE,
                )
                .await?;
            self.cluster.advance_clock(FAR_PAST_ANY_GRACE).await?;
            self.cluster
                .until_reapers_passed(ExpiryKind::StopGrace)
                .await?;
            let duplicate = accepted(&self.duplicator, self.call()?).await?;
            assert_eq!(duplicate.call_id(), first.call_id());
            let marker = Behaviour::Answer.order_id("ignored-marker");
            let served = bounded(
                "the marker call",
                GRACE,
                accepted(&self.caller, create_call(&marker, LONGEST_CALL)?)
                    .await?
                    .result(),
            )
            .await?;
            assert!(
                matches!(served, ostrel_sdk::Completion::Response(_)),
                "{served:?}"
            );
            let first_id = first.call_id();
            self.responder.release("held").await?;
            for handle in [first, duplicate] {
                let ended = bounded(
                    "a party of the cancelled call ending",
                    GRACE,
                    handle.result(),
                )
                .await?;
                let ostrel_sdk::Completion::Failed(failure) = ended else {
                    return Err(
                        format!("a party was expected to be told the cancel: {ended:?}").into(),
                    );
                };
                assert_eq!(
                    (failure.code(), failure.executed()),
                    (OutcomeCode::Cancelled, Executed::Unknown)
                );
            }
            let reader = self.schedule.first_node;
            until(
                "the cancelled call completed in the Backend",
                GRACE,
                || async {
                    let status = recorded(&self.cluster, reader, first_id).await.ok()?;
                    (status.state() == WireState::Completed).then_some(())
                },
            )
            .await?;
            let status = recorded(&self.cluster, reader, first_id).await?;
            assert_eq!(
                triple(outcome_of(&status)?),
                (WireCode::Ok, WireExecuted::Yes, ""),
                "the late result of the handler is the outcome the call is recorded with"
            );
            Ok(())
        }

        /// The responder of the running first call dies, the duplicate attaches, and the call is redelivered to a
        /// standby once the lease has ended: the call runs once on each responder, never on both at once.
        async fn responder_killed(&mut self) -> Test {
            let first = accepted(&self.caller, self.call()?).await?;
            self.responder
                .event("the first call starting", &self.started, GRACE)
                .await?;
            let session = self
                .cluster
                .session_serving(Orders::CREATE, "warehouse")
                .await?;
            let mut standby =
                self.cluster
                    .responder_at(&self.responder_front.endpoint(), "warehouse", 4)?;
            standby.until_ready(GRACE).await?;
            let killed = self
                .cluster
                .kill_responder(&mut self.responder, None, &session)
                .await?;
            let duplicate = accepted(&self.duplicator, self.call()?).await?;
            assert_eq!(duplicate.call_id(), first.call_id());
            let running_call = first.call_id().to_string();
            self.cluster
                .advance_clock_past_the_lease(
                    Orders::CREATE,
                    1,
                    &[Dead::new(&killed, &running_call)],
                )
                .await?;
            standby
                .event("the redelivered call", &self.started, GRACE)
                .await?;
            standby.release("held").await?;
            ended_ok(first, &self.order, &self.cluster).await?;
            ended_ok(duplicate, &self.order, &self.cluster).await?;
            Ok(standby.exactly(&self.started, 1).await?)
        }
    }

    /// What a stop-grace case draws: the node that admits, the node that sends the duplicate and, with the
    /// responder's node fixed by the first, nothing else: the point of the cancel is the same in every case.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct GraceSchedule {
        first_node: usize,
        duplicate_node: usize,
    }

    /// Every pair of an admitting and a duplicate node: nine cases, of which the committed seeds draw a
    /// subset that the coverage test names.
    fn grace_schedule_of(chaos: &mut Chaos) -> GraceSchedule {
        let first_node = chaos.which_of("admitting node", [0_usize, 1, 2]);
        let duplicate_node = chaos.which_of("duplicate node", [0_usize, 1, 2]);
        GraceSchedule {
            first_node,
            duplicate_node,
        }
    }

    const STOP_GRACE: Duration = Duration::from_mins(5);
    /// How long the first call runs before it is cancelled: a grace measured from the claim of the attempt and
    /// not from the cancel is over by the time the duplicate comes.
    const RUNNING_BEFORE_THE_CANCEL: Duration = Duration::from_mins(3);
    const A_MINUTE_BEFORE_THE_GRACE_ENDS: Duration = Duration::from_mins(4);
    const PAST_THE_GRACE: Duration = Duration::from_mins(2);

    /// With a stop grace the call a caller cancelled stays stopping while its handler ignores the cancel, and its
    /// key stays taken: a duplicate before the grace ends attaches and starts nothing, which a marker call served
    /// after the clock moved shows; once the grace ended on the clock the key is free and the same request starts
    /// a second execution.
    async fn play_with_a_stop_grace(schedule: GraceSchedule) -> Test {
        let cluster = cluster_with(ostrel_e2e::cluster::ClusterOptions {
            timing: Timing {
                stop_grace: Some(STOP_GRACE),
                ..options().timing
            },
            ..options()
        })
        .await?;
        let mut responder = cluster.responder((schedule.first_node + 1) % NODES, "warehouse", 4)?;
        let caller = cluster.client(schedule.first_node).await?;
        let duplicator = cluster.client(schedule.duplicate_node).await?;
        responder.until_ready(GRACE).await?;
        let order = Behaviour::AfterCancelled("held".to_owned()).order_id("graced");
        let started = format!("started {order}");
        let call = || create_call(&order, LONGEST_CALL);

        let first = accepted(&caller, call()?).await?;
        responder
            .event("the first call starting", &started, GRACE)
            .await?;
        until_call_watched(&cluster, schedule.first_node, first.call_id()).await?;
        cluster.advance_clock(RUNNING_BEFORE_THE_CANCEL).await?;
        first
            .cancel(CancelReason::try_from("no longer wanted".to_owned())?)
            .await?;
        responder
            .event(
                "the handler told of the cancel",
                &format!("cancelled {order}"),
                GRACE,
            )
            .await?;
        let first_id = first.call_id();

        cluster
            .advance_clock(A_MINUTE_BEFORE_THE_GRACE_ENDS)
            .await?;
        cluster.until_reapers_passed(ExpiryKind::StopGrace).await?;
        let attached = accepted(&duplicator, call()?).await?;
        assert_eq!(attached.call_id(), first_id);
        let same_node = schedule.first_node == schedule.duplicate_node;
        until_call_watched_by(
            &cluster,
            schedule.duplicate_node,
            first_id,
            if same_node { 2 } else { 1 },
        )
        .await?;
        let marker_order = Behaviour::Answer.order_id("grace-marker");
        let served = bounded(
            "the marker call",
            GRACE,
            accepted(&caller, create_call(&marker_order, LONGEST_CALL)?)
                .await?
                .result(),
        )
        .await?;
        assert!(
            matches!(served, ostrel_sdk::Completion::Response(_)),
            "{served:?}"
        );
        responder.exactly(&started, 1).await?;

        cluster.advance_clock(PAST_THE_GRACE).await?;
        cluster.until_reapers_passed(ExpiryKind::StopGrace).await?;
        let first_ended = bounded("the cancelled call ending", GRACE, first.result()).await?;
        let attached_ended = bounded("the attached call ending", GRACE, attached.result()).await?;
        for ended in [first_ended, attached_ended] {
            let ostrel_sdk::Completion::Failed(failure) = ended else {
                return Err(format!("the cancelled call was expected to fail: {ended:?}").into());
            };
            assert_eq!(failure.code(), OutcomeCode::Cancelled);
        }
        let second = accepted(&duplicator, call()?).await?;
        assert_ne!(second.call_id(), first_id);
        responder
            .event("the second execution starting", &started, GRACE)
            .await?;
        responder.exactly(&started, 2).await?;
        responder.release("held").await?;
        Ok(())
    }

    async fn run_with_a_stop_grace(case: usize) -> Test {
        let (schedule, chaos) = seeded_schedule(case, &SEEDS, grace_schedule_of)?;
        play_with_a_stop_grace(schedule)
            .await
            .map_err(|failed| format!("{failed}; {} => {schedule:?}", chaos.schedule()).into())
    }

    mod with_a_stop_grace {
        use super::*;

        #[test]
        fn the_committed_seeds_draw_a_duplicate_through_the_node_of_the_first_call_and_through_each_other_node()
         {
            let schedules: Vec<GraceSchedule> = SEEDS
                .iter()
                .map(|seed| grace_schedule_of(&mut Chaos::seeded(*seed)))
                .collect();
            assert!(schedules.iter().any(|s| s.duplicate_node == s.first_node));
            for node in 0..NODES {
                assert!(
                    schedules.iter().any(|s| s.first_node == node),
                    "admitting node {node}"
                );
                assert!(
                    schedules.iter().any(|s| s.duplicate_node == node),
                    "duplicate node {node}"
                );
            }
        }

        macro_rules! case {
            ($name:ident, $index:expr, $seed:expr) => {
                seed_case!(SEEDS, $name, $index, $seed, run_with_a_stop_grace);
            };
        }

        case!(seed_1, 0, 1);
        case!(seed_2, 1, 2);
        case!(seed_3, 2, 3);
        case!(seed_4, 3, 4);
        case!(seed_5, 4, 5);
        case!(seed_6, 5, 6);
        case!(seed_7, 6, 7);
        case!(seed_23, 7, 23);
    }

    macro_rules! case {
        ($name:ident, $index:expr, $seed:expr) => {
            seed_case!(PLAIN_SEEDS, $name, $index, $seed, run);
        };
    }

    case!(seed_1, 0, 1);
    case!(seed_8, 1, 8);
    case!(seed_17, 2, 17);
    case!(seed_2, 3, 2);
    case!(seed_18, 4, 18);
    case!(seed_5, 5, 5);

    #[test]
    fn the_committed_seeds_hit_every_point_with_a_duplicate_through_another_node_and_every_admitting_node_and_a_duplicate_through_each_node()
     {
        let schedules: Vec<Schedule> = PLAIN_SEEDS
            .iter()
            .map(|seed| schedule_of(&mut Chaos::seeded(*seed)))
            .collect();
        for point in POINTS {
            assert!(
                schedules
                    .iter()
                    .any(|s| s.point == point && s.duplicate_through() != s.first_node),
                "{point:?}"
            );
        }
        for node in 0..NODES {
            assert!(
                schedules.iter().any(|s| s.first_node == node),
                "admitting node {node}"
            );
            assert!(
                schedules.iter().any(|s| s.duplicate_node == node),
                "duplicate node {node}"
            );
        }
    }
}

mod exact_quotas {
    //! An exact quota admits exactly its budget through three nodes under a storm of three times that many calls
    //! sent together, whichever node is killed before or after the storm: the rest are `THROTTLED` with a
    //! `retry_after`, and the calls a killed node admitted keep their slots until they end.

    use std::time::Duration;

    use ostrel_backend::types::ExpiryKind;
    use ostrel_e2e::chaos::{Chaos, SEEDS};
    use ostrel_e2e::cluster::Cluster;
    use ostrel_e2e::config_options::ConfigOptions;
    use ostrel_e2e::interference::Interventions;
    use ostrel_e2e::metrics;
    use ostrel_e2e::responder_process::ResponderProcess;
    use ostrel_e2e::retry_wait::Wait;
    use ostrel_e2e::wait::{GRACE, bounded, until};
    use ostrel_e2e::warehouse::Behaviour;
    use ostrel_gateway_proto::identifiers::CallId;
    use ostrel_gateway_proto::ostrel::gateway::v1::CallState as WireState;
    use ostrel_sdk::{Client, Executed, OutcomeCode};
    use tokio::task::JoinSet;

    use super::no_call_is_lost::{DISPATCH_GRACE, NODES, survivor_of};
    use crate::chaos_support::{
        Answer, Refusal, held_call, kill_node, seed_case, seeded_schedule, storm,
    };
    use crate::quotas::{
        CALL_TIMEOUT, CREATE, MOVE, PAST_THE_NODE_LEASE, SLOW_RATE, WHOLE, ended_as, quota_options,
        rate_quota, slots_quota,
    };
    use crate::support::{Test, accepted, cluster_with, move_call, recorded};

    /// The exact budget of a quota, and what a storm sends at it.
    const BUDGET: usize = 4;
    const STORM: usize = 3 * BUDGET;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum When {
        Before,
        /// The victim holds the dispatch of every call it admitted, so those calls are admitted in the Backend
        /// and unanswered while the storm runs; it is killed once the storm is answered.
        During,
        After,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) struct Schedule {
        pub victim: usize,
        pub when: When,
        /// The node each of the `BUDGET` held calls of the concurrency family is admitted through, in the order
        /// they are admitted; at least one is the victim.
        pub admitting: [usize; BUDGET],
    }

    const ADMITTING_NODE_OF: [&str; BUDGET] = [
        "node admitting the first held call",
        "node admitting the second held call",
        "node admitting the third held call",
        "node admitting the fourth held call",
    ];

    pub(super) fn schedule_of(chaos: &mut Chaos) -> Schedule {
        let victim = chaos.which_of("victim", [0_usize, 1, 2]);
        let when = chaos.at_which_of("kill", [When::Before, When::During, When::After]);
        let through_the_victim =
            chaos.which_of("held call admitted through the victim", [0_usize, 1, 2, 3]);
        let mut admitting = [victim; BUDGET];
        for (position, name) in ADMITTING_NODE_OF.iter().enumerate() {
            let drawn = chaos.which_of(name, [0_usize, 1, 2]);
            if let Some(node) = admitting.get_mut(position)
                && position != through_the_victim
            {
                *node = drawn;
            }
        }
        Schedule {
            victim,
            when,
            admitting,
        }
    }

    fn seeded(case: usize) -> Result<(Schedule, Chaos), Box<dyn std::error::Error>> {
        seeded_schedule(case, &SEEDS, schedule_of)
    }

    /// The nodes that run during the storm, each with a caller connected to it.
    async fn live_callers(
        cluster: &Cluster,
        schedule: Schedule,
    ) -> Result<Vec<Client>, Box<dyn std::error::Error>> {
        let mut callers = Vec::new();
        for node in 0..NODES {
            if schedule.when == When::After || node != schedule.victim {
                callers.push(cluster.client(node).await?);
            }
        }
        Ok(callers)
    }

    async fn concurrency(case: usize) -> Test {
        let (schedule, chaos) = seeded(case)?;
        play_concurrency(schedule)
            .await
            .map_err(|failed| format!("{failed}; {} => {schedule:?}", chaos.schedule()).into())
    }

    /// The refusal of a call that finds every slot held: `THROTTLED`, never executed, to be retried at once.
    fn throttled_at_once() -> Refusal {
        (
            OutcomeCode::Throttled,
            Executed::No,
            String::new(),
            Some(Duration::ZERO),
        )
    }

    /// What each node has admitted so far: the count of its admission timer.
    async fn admitted_by_each_node(
        cluster: &Cluster,
    ) -> Result<Vec<f64>, Box<dyn std::error::Error>> {
        let mut admitted = Vec::new();
        for node in &cluster.nodes {
            let samples = metrics::parse(&node.metrics().await?);
            admitted.push(metrics::sum(
                &samples,
                "ostrel_admission_duration_seconds_count",
                &[],
            ));
        }
        Ok(admitted)
    }

    /// The ids of the calls the Backend holds a record of.
    async fn recorded_calls(cluster: &Cluster) -> Result<Vec<String>, Box<dyn std::error::Error>> {
        let mut ids: Vec<String> = cluster
            .redis
            .call_record_keys()
            .await?
            .iter()
            .filter(|key| !key.ends_with(":result"))
            .filter_map(|key| key.rsplit_once("call:").map(|(_, id)| id.to_owned()))
            .collect();
        ids.sort();
        ids.dedup();
        Ok(ids)
    }

    /// The launch token of the victim and the interventions on it.
    fn victim_of(
        cluster: &Cluster,
        schedule: Schedule,
    ) -> Result<(Interventions, String), Box<dyn std::error::Error>> {
        let launch = cluster
            .nodes
            .get(schedule.victim)
            .map(|node| node.launch_token().to_owned())
            .ok_or("the victim is no node")?;
        Ok((Interventions::in_dir(cluster.dir().to_path_buf()), launch))
    }

    async fn until_held_dispatches(
        interventions: &Interventions,
        launch: &str,
        wanted: usize,
    ) -> Test {
        until("the victim holding a dispatch", GRACE, || async {
            let said = interventions.acknowledged(launch).ok()?;
            (said.iter().filter(|line| *line == "held dispatch").count() == wanted).then_some(())
        })
        .await?;
        Ok(())
    }

    /// What a start that never answered ended with once its node was killed.
    type Unanswered = Option<(OutcomeCode, Executed)>;

    async fn unanswered_after_the_kill(mut starts: JoinSet<Unanswered>, held: usize) -> Test {
        let mut ended = Vec::new();
        while let Some(done) = bounded("a held start ending", GRACE * 3, starts.join_next()).await?
        {
            ended.push(done?);
        }
        assert_eq!(
            ended,
            vec![Some((OutcomeCode::Unavailable, Executed::Unknown)); held],
            "the starts of the calls the killed node held"
        );
        Ok(())
    }

    /// Admits the `BUDGET` held calls one by one in the scheduled order and answers what the Backend knew before,
    /// the starts the victim holds and their tags. The calls through the victim are held after their admit was
    /// applied when the kill is `During`; the others are running at the responder once this answers.
    async fn admit_in_order(
        cluster: &Cluster,
        schedule: Schedule,
        everyone: &[Client],
        responder: &ResponderProcess,
    ) -> Result<(Vec<String>, JoinSet<Unanswered>, Vec<String>), Box<dyn std::error::Error>> {
        let (interventions, launch) = victim_of(cluster, schedule)?;
        let known = recorded_calls(cluster).await?;

        let before = admitted_by_each_node(cluster).await?;
        if schedule.when == When::During {
            interventions.hold(&launch, "dispatch")?;
        }
        let mut held_by_the_victim = JoinSet::new();
        let mut held_tags = Vec::new();
        for (position, node) in schedule.admitting.iter().enumerate() {
            let caller = everyone.get(*node).ok_or("no caller of the node")?;
            let tag = format!("slot-{position}");
            if schedule.when == When::During && *node == schedule.victim {
                let caller = caller.clone();
                let call = held_call(&tag)?;
                held_by_the_victim.spawn(async move {
                    caller
                        .start(call)
                        .await
                        .err()
                        .map(|failure| (failure.code(), failure.executed()))
                });
                held_tags.push(tag);
                until_held_dispatches(&interventions, &launch, held_tags.len()).await?;
            } else {
                accepted(caller, held_call(&tag)?).await?;
                responder
                    .event(
                        "a held call starting",
                        &format!(
                            "started {}",
                            Behaviour::Gate("held".to_owned()).order_id(&tag)
                        ),
                        GRACE,
                    )
                    .await?;
            }
        }
        let after = admitted_by_each_node(cluster).await?;
        let by_node: Vec<f64> = after
            .iter()
            .zip(&before)
            .map(|(after, before)| after - before)
            .collect();
        let expected: Vec<f64> = (0..NODES)
            .map(|node| {
                f64::from(
                    u8::try_from(
                        schedule
                            .admitting
                            .iter()
                            .filter(|admitting| **admitting == node)
                            .count(),
                    )
                    .unwrap_or(u8::MAX),
                )
            })
            .collect();
        assert_eq!(by_node, expected, "the calls each node admitted");

        Ok((known, held_by_the_victim, held_tags))
    }

    /// Releases the held calls and answers once every admitted call is completed in the Backend and the slot of an
    /// ended call is free again.
    async fn ends_and_frees(
        cluster: &Cluster,
        schedule: Schedule,
        responder: &mut ResponderProcess,
        admitted: Vec<String>,
        survivor: &Client,
    ) -> Test {
        responder.release("held").await?;
        for id in admitted {
            let id: CallId = id.parse()?;
            until(
                "an admitted call completed in the Backend",
                GRACE * 3,
                || async {
                    let status = recorded(cluster, survivor_of(schedule.victim), id)
                        .await
                        .ok()?;
                    (status.state() == WireState::Completed).then_some(())
                },
            )
            .await?;
        }
        let freed = storm(
            std::slice::from_ref(survivor),
            vec![move_call(
                &Behaviour::Answer,
                "after-the-end",
                CALL_TIMEOUT,
            )?],
        )
        .await?;
        assert!(
            matches!(freed.as_slice(), [(_, Answer::Admitted(_))]),
            "the slot of an ended call is free"
        );
        Ok(())
    }

    async fn play_concurrency(schedule: Schedule) -> Test {
        let mut options = quota_options(
            NODES,
            &slots_quota("move-slots", MOVE, u32::try_from(BUDGET)?),
            ConfigOptions::default(),
        );
        options.timing.dispatch_grace = DISPATCH_GRACE;
        options.extra.interference = true;
        let mut cluster = cluster_with(options).await?;
        let mut responder = cluster.responder(survivor_of(schedule.victim), "warehouse", 16)?;
        let mut everyone = Vec::new();
        for node in 0..NODES {
            everyone.push(cluster.client(node).await?);
        }
        responder.until_ready(GRACE).await?;
        let (known, held_by_the_victim, held_tags) =
            admit_in_order(&cluster, schedule, &everyone, &responder).await?;
        if schedule.when == When::Before {
            kill_node(&mut cluster, schedule.victim).await?;
        }
        let callers: Vec<Client> = everyone
            .iter()
            .enumerate()
            .filter(|(node, _)| schedule.when != When::Before || *node != schedule.victim)
            .map(|(_, caller)| caller.clone())
            .collect();
        let calls = (BUDGET..STORM)
            .map(|number| held_call(&format!("slot-{number}")))
            .collect::<Result<Vec<_>, _>>()?;
        let refused = storm(&callers, calls).await?;
        let refused: Vec<_> = refused
            .into_iter()
            .map(|(_, answer)| match answer {
                Answer::Refused(refusal) => Some(refusal),
                Answer::Admitted(_) | Answer::Unexpected(_) => None,
            })
            .collect();
        assert_eq!(refused, vec![Some(throttled_at_once()); STORM - BUDGET]);
        let admitted: Vec<String> = recorded_calls(&cluster)
            .await?
            .into_iter()
            .filter(|id| !known.contains(id))
            .collect();
        assert_eq!(admitted.len(), BUDGET, "the calls the Backend admitted");

        if schedule.when != When::Before {
            kill_node(&mut cluster, schedule.victim).await?;
        }
        unanswered_after_the_kill(held_by_the_victim, held_tags.len()).await?;
        cluster
            .advance_clock_past_a_node_lease(PAST_THE_NODE_LEASE)
            .await?;
        cluster.until_reapers_passed(ExpiryKind::NodeLease).await?;
        let survivor = cluster.client(survivor_of(schedule.victim)).await?;
        let more = storm(
            std::slice::from_ref(&survivor),
            vec![held_call("more-0")?, held_call("more-1")?],
        )
        .await?;
        assert!(
            more.iter().all(|answer| matches!(answer, (_, Answer::Refused(refusal)) if *refusal == throttled_at_once())),
            "a call is admitted although every slot is held, even those admitted through the lost node"
        );

        if !held_tags.is_empty() {
            cluster.advance_clock(DISPATCH_GRACE).await?;
            for tag in &held_tags {
                responder
                    .event(
                        "a call the lost node held starting",
                        &format!(
                            "started {}",
                            Behaviour::Gate("held".to_owned()).order_id(tag)
                        ),
                        GRACE,
                    )
                    .await?;
            }
        }
        ends_and_frees(&cluster, schedule, &mut responder, admitted, &survivor).await
    }

    async fn rate(case: usize) -> Test {
        let (schedule, chaos) = seeded(case)?;
        Box::pin(play_rate(schedule))
            .await
            .map_err(|failed| format!("{failed}; {} => {schedule:?}", chaos.schedule()).into())
    }

    async fn play_rate(schedule: Schedule) -> Test {
        let mut options = quota_options(
            NODES,
            &rate_quota(
                "create-rate",
                CREATE,
                SLOW_RATE,
                u32::try_from(BUDGET)?,
                "exact",
            ),
            ConfigOptions::default(),
        );
        options.extra.interference = true;
        let mut cluster = cluster_with(options).await?;
        let responder = cluster.responder(survivor_of(schedule.victim), "warehouse", 16)?;
        let callers = live_callers(&cluster, schedule).await?;
        responder.until_ready(GRACE).await?;
        if schedule.when == When::Before {
            kill_node(&mut cluster, schedule.victim).await?;
        }
        let known = recorded_calls(&cluster).await?;
        let (interventions, launch) = victim_of(&cluster, schedule).ok().unzip();
        let mut held_by_the_victim = JoinSet::new();
        let held = usize::from(schedule.when == When::During);
        if held == 1 {
            let (interventions, launch) =
                interventions.zip(launch).ok_or("the victim is no node")?;
            interventions.hold(&launch, "dispatch")?;
            let victim = cluster.client(schedule.victim).await?;
            let call = crate::support::create_call(
                &Behaviour::Answer.order_id("rate-held"),
                CALL_TIMEOUT,
            )?;
            held_by_the_victim.spawn(async move {
                victim
                    .start(call)
                    .await
                    .err()
                    .map(|failure| (failure.code(), failure.executed()))
            });
            until_held_dispatches(&interventions, &launch, 1).await?;
        }
        let mut sent = JoinSet::new();
        for number in 0..STORM - held {
            let caller = callers
                .get(number % callers.len())
                .ok_or("no caller")?
                .clone();
            let call = crate::support::create_call(
                &Behaviour::Answer.order_id(&format!("rate-{number}")),
                CALL_TIMEOUT,
            )?;
            sent.spawn(async move { caller.call(call).await });
        }
        let mut ended = Vec::new();
        while let Some(done) =
            bounded("a call of the storm ending", GRACE * 4, sent.join_next()).await?
        {
            ended.push(ended_as(done?, WHOLE)?);
        }
        let ok = crate::quotas::ok();
        let throttled = crate::quotas::throttled(Wait::Whole);
        assert_eq!(
            ended.iter().filter(|end| **end == ok).count(),
            BUDGET - held,
            "{ended:?}"
        );
        assert_eq!(
            ended.iter().filter(|end| **end == throttled).count(),
            STORM - BUDGET,
            "{ended:?}"
        );
        let admitted = recorded_calls(&cluster)
            .await?
            .into_iter()
            .filter(|id| !known.contains(id))
            .count();
        assert_eq!(admitted, BUDGET, "the calls the Backend admitted");

        if schedule.when != When::Before {
            kill_node(&mut cluster, schedule.victim).await?;
        }
        unanswered_after_the_kill(held_by_the_victim, held).await?;
        let survivor = cluster.client(survivor_of(schedule.victim)).await?;
        let later =
            crate::support::create_call(&Behaviour::Answer.order_id("rate-later"), CALL_TIMEOUT)?;
        let completion = bounded("the later call ending", GRACE * 4, survivor.call(later)).await?;
        assert_eq!(ended_as(completion, WHOLE)?, throttled);
        Ok(())
    }

    macro_rules! cases {
        ($module:ident, $run:ident) => {
            mod $module {
                use super::*;

                macro_rules! case {
                    ($name:ident, $index:expr, $seed:expr) => {
                        seed_case!(SEEDS, $name, $index, $seed, $run);
                    };
                }

                case!(seed_1, 0, 1);
                case!(seed_2, 1, 2);
                case!(seed_3, 2, 3);
                case!(seed_4, 3, 4);
                case!(seed_5, 4, 5);
                case!(seed_6, 5, 6);
                case!(seed_7, 6, 7);
                case!(seed_23, 7, 23);
            }
        };
    }

    cases!(concurrency_slots, concurrency);
    cases!(call_rate, rate);

    #[test]
    fn the_committed_seeds_kill_each_node_before_and_after_the_storm() {
        let schedules: Vec<Schedule> = SEEDS
            .iter()
            .map(|seed| schedule_of(&mut Chaos::seeded(*seed)))
            .collect();
        for victim in 0..NODES {
            assert!(
                schedules.iter().any(|s| s.victim == victim),
                "node {victim}"
            );
        }
        for when in [When::Before, When::During, When::After] {
            assert!(schedules.iter().any(|s| s.when == when), "{when:?}");
        }
    }
}
