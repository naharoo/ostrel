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
    cluster.until_serving(&caller).await?;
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
    cluster.until_serving(&caller).await?;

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
    //! Recovery that waits for a poll waits for the nodes' `poll_interval`, which runs on the runtime's clock and not
    //! on the Backend's, so the scenarios leave it at its short default.

    use std::time::Duration;

    use ostrel_e2e::chaos::{Chaos, REPLAY_VAR, SEEDS, seed_of_case};
    use ostrel_e2e::cluster::{Cluster, ClusterOptions};
    use ostrel_e2e::interference::Interventions;
    use ostrel_e2e::node::Node;
    use ostrel_e2e::node_config::Timing;
    use ostrel_e2e::proxy::Proxy;
    use ostrel_e2e::responder_process::ResponderProcess;
    use ostrel_e2e::wait::{GRACE, bounded};
    use ostrel_e2e::warehouse::Behaviour;
    use ostrel_proto::ostrel::gateway::v1::{Executed as WireExecuted, OutcomeCode as WireCode};
    use ostrel_sdk::{CallHandle, Client, Completion, Executed, OutcomeCode};
    use ostrel_testkit::example_contract::{Orders, pb};
    use prost::Message as _;

    use crate::support::{
        LEASE_TTL, LONGEST_CALL, Test, accepted, cluster_with, create_call, on_a_manual_clock,
        outcome_of, recorded, registrations_kept_their_sessions, triple,
    };

    /// How long a call may be admitted and not dispatched before the watchdog of a surviving node dispatches it.
    const DISPATCH_GRACE: Duration = Duration::from_mins(5);
    /// A keepalive makes the node read the call again, so that a keepalive within a scenario's bound would recover a
    /// dropped notification beside the poll: out of reach, only the poll does.
    const KEEPALIVE_OUT_OF_REACH: Duration = ostrel_e2e::wait::CALL_TIMEOUT_NO_DELAY_REACHES;
    const NODES: usize = 3;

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

    fn survivor_of(victim: usize) -> usize {
        (victim + 1) % NODES
    }

    fn options() -> ClusterOptions {
        let manual = on_a_manual_clock(NODES);
        ClusterOptions {
            timing: Timing {
                dispatch_grace: DISPATCH_GRACE,
                invoke_keepalive_interval: KEEPALIVE_OUT_OF_REACH,
                ..manual.timing
            },
            ..manual
        }
    }

    async fn ended_ok(handle: CallHandle, order: &str, cluster: &Cluster) -> Test {
        let call_id = handle.call_id();
        let completion = bounded("the call ending", GRACE * 3, handle.result()).await?;
        answered_ok(completion, call_id, order, cluster).await
    }

    async fn answered_ok(
        completion: Completion,
        call_id: ostrel_proto::identifiers::CallId,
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
        let replay = std::env::var(REPLAY_VAR).ok();
        let seed = seed_of_case(case, replay.as_deref())?;
        let mut chaos = Chaos::seeded(seed);
        let schedule = schedule_of(&mut chaos);
        play(schedule)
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
            cluster.until_serving(&caller).await?;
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

        fn victim_pid(&self) -> Result<u32, Box<dyn std::error::Error>> {
            Ok(self
                .cluster
                .nodes
                .get(self.schedule.victim)
                .and_then(Node::pid)
                .ok_or("the victim has no process")?)
        }

        /// Kills the victim and points both proxies that front it at a survivor.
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
            let pid = self.victim_pid()?;
            self.interventions.hold(pid, "dispatch")?;
            let call = create_call(&self.order_a, LONGEST_CALL)?;
            let caller = self.caller.clone();
            let (repointed, node_replaced) = tokio::sync::oneshot::channel::<()>();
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
                node_replaced.await.map_err(|gone| gone.to_string())?;
                let handle = accepted(&caller, call)
                    .await
                    .map_err(|refused| refused.to_string())?;
                let call_id = handle.call_id();
                Ok((call_id, handle.result().await))
            });
            self.interventions
                .until_acknowledged(pid, "held dispatch")
                .await?;
            self.kill_victim().await?;
            repointed.send(()).map_err(|()| "the caller was gone")?;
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
                    let mut standby = self.cluster.responder_at(
                        &self.responder_front.endpoint(),
                        "warehouse",
                        4,
                    )?;
                    standby.until_ready(GRACE).await?;
                    let before = self
                        .cluster
                        .redis
                        .registered_sessions(Orders::CREATE)
                        .await?;
                    self.responder.kill().await?;
                    self.cluster
                        .advance_clock_renewing(
                            LEASE_TTL + Duration::from_secs(1),
                            Orders::CREATE,
                            1,
                        )
                        .await?;
                    registrations_kept_their_sessions(&self.cluster, Orders::CREATE, &before)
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
            let pid = self.victim_pid()?;
            self.interventions.drop_notifications(pid, "CallChanged")?;
            self.responder.release("held").await?;
            self.interventions
                .until_acknowledged(pid, "dropped CallChanged")
                .await?;
            self.both_end_ok(Some(a), b).await?;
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
            const _: () = assert!(SEEDS[$index] == $seed, "the case is named after its seed");

            #[tokio::test(flavor = "multi_thread")]
            async fn $name() -> Test {
                run($index).await
            }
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

    #[test]
    fn the_committed_seeds_hit_every_point_every_victim_and_both_faults_of_a_running_attempt() {
        let schedules: Vec<Schedule> = SEEDS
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
}
