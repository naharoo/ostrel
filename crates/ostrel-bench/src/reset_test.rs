use std::cell::{Cell, RefCell};
use std::time::Duration;

use super::{
    Attempt, CadenceError, Fleet, ResetError, ResetRunner, benchmark_runs, establish, reset,
};

const NO_PACE: Duration = Duration::ZERO;

/// A reset that records itself and replaces the nodes: each one moves every node to new endpoints, as a service
/// taken to zero tasks and back does.
struct Runner<'a> {
    events: &'a RefCell<Vec<String>>,
    generation: &'a Cell<usize>,
    answer: Result<Option<i32>, String>,
}

impl ResetRunner for Runner<'_> {
    fn run(&self) -> impl Future<Output = Result<Option<i32>, String>> {
        self.events.borrow_mut().push("reset".to_owned());
        self.generation.set(self.generation.get() + 1);
        std::future::ready(self.answer.clone())
    }
}

/// What the rig is established as: the endpoints of the generation of nodes it found.
#[derive(Debug, PartialEq, Eq)]
struct Rig {
    endpoints: Vec<String>,
}

/// Nodes that show themselves to the rig only after `lag` tries of a generation, and then at the endpoints of that
/// generation; or are refused.
struct Nodes<'a> {
    events: &'a RefCell<Vec<String>>,
    generation: &'a Cell<usize>,
    lag: usize,
    tries_of_this_generation: Cell<(usize, usize)>,
    refuse: Option<&'a str>,
    never_ready: bool,
}

impl<'a> Nodes<'a> {
    fn new(events: &'a RefCell<Vec<String>>, generation: &'a Cell<usize>) -> Self {
        Self {
            events,
            generation,
            lag: 0,
            tries_of_this_generation: Cell::new((0, 0)),
            refuse: None,
            never_ready: false,
        }
    }
}

impl Fleet for Nodes<'_> {
    type Rig = Rig;

    fn establish(&self) -> impl Future<Output = Attempt<Rig>> {
        let generation = self.generation.get();
        let (seen, tries) = self.tries_of_this_generation.get();
        let tries = if seen == generation { tries + 1 } else { 1 };
        self.tries_of_this_generation.set((generation, tries));
        self.events.borrow_mut().push("establish".to_owned());
        std::future::ready(if let Some(why) = self.refuse {
            Attempt::Refused(why.to_owned())
        } else if self.never_ready || tries <= self.lag {
            Attempt::NotYet(format!("node b of generation {generation} is not ready"))
        } else {
            Attempt::Ready(Rig {
                endpoints: ["a", "b", "c"]
                    .map(|node| format!("generation{generation}-{node}"))
                    .to_vec(),
            })
        })
    }
}

fn runner<'a>(
    events: &'a RefCell<Vec<String>>,
    generation: &'a Cell<usize>,
    answer: Result<Option<i32>, String>,
) -> Runner<'a> {
    Runner {
        events,
        generation,
        answer,
    }
}

#[tokio::test]
async fn a_reset_runs_the_command_then_establishes_the_rig_on_the_nodes_as_they_are_now() {
    let (events, generation) = (RefCell::new(Vec::new()), Cell::new(0));
    let rig = reset(
        &runner(&events, &generation, Ok(Some(0))),
        &Nodes::new(&events, &generation),
        5,
        NO_PACE,
    )
    .await
    .expect("the reset succeeds");
    assert_eq!(*events.borrow(), ["reset", "establish"]);
    assert_eq!(
        rig.endpoints,
        ["generation1-a", "generation1-b", "generation1-c"]
    );
}

#[tokio::test]
async fn a_command_that_exits_non_zero_stops_the_run_with_its_status_and_no_node_is_asked() {
    let (events, generation) = (RefCell::new(Vec::new()), Cell::new(0));
    let failed = reset(
        &runner(&events, &generation, Ok(Some(7))),
        &Nodes::new(&events, &generation),
        5,
        NO_PACE,
    )
    .await;
    assert_eq!(failed.err(), Some(ResetError::Failed(Some(7))));
    assert_eq!(
        ResetError::Failed(Some(7)).to_string(),
        "the reset command exited with status 7"
    );
    assert_eq!(*events.borrow(), ["reset"]);
}

#[tokio::test]
async fn a_command_ended_by_a_signal_is_a_failure_that_says_so() {
    let (events, generation) = (RefCell::new(Vec::new()), Cell::new(0));
    let failed = reset(
        &runner(&events, &generation, Ok(None)),
        &Nodes::new(&events, &generation),
        5,
        NO_PACE,
    )
    .await;
    assert_eq!(failed.err(), Some(ResetError::Failed(None)));
    assert_eq!(
        ResetError::Failed(None).to_string(),
        "the reset command was ended by a signal"
    );
}

#[tokio::test]
async fn a_command_that_cannot_be_started_is_a_failure_that_says_why() {
    let (events, generation) = (RefCell::new(Vec::new()), Cell::new(0));
    let failed = reset(
        &runner(&events, &generation, Err("no such shell".to_owned())),
        &Nodes::new(&events, &generation),
        5,
        NO_PACE,
    )
    .await;
    assert_eq!(
        failed.err(),
        Some(ResetError::NotStarted("no such shell".to_owned()))
    );
    assert_eq!(
        ResetError::NotStarted("no such shell".to_owned()).to_string(),
        "the reset command could not be started: no such shell"
    );
}

#[tokio::test]
async fn nodes_that_show_themselves_late_are_tried_again_until_they_do() {
    let (events, generation) = (RefCell::new(Vec::new()), Cell::new(0));
    let mut nodes = Nodes::new(&events, &generation);
    nodes.lag = 2;
    let rig = reset(
        &runner(&events, &generation, Ok(Some(0))),
        &nodes,
        5,
        NO_PACE,
    )
    .await
    .expect("the third try finds them");
    assert_eq!(
        *events.borrow(),
        ["reset", "establish", "establish", "establish"]
    );
    assert_eq!(
        rig.endpoints.first().map(String::as_str),
        Some("generation1-a")
    );
}

#[tokio::test]
async fn nodes_that_never_become_ready_are_tried_exactly_the_attempts_allowed_and_the_last_reason_is_named()
 {
    let (events, generation) = (RefCell::new(Vec::new()), Cell::new(0));
    let mut nodes = Nodes::new(&events, &generation);
    nodes.never_ready = true;
    let failed = reset(
        &runner(&events, &generation, Ok(Some(0))),
        &nodes,
        3,
        NO_PACE,
    )
    .await;
    let expected = ResetError::NotReady {
        attempts: 3,
        last: "node b of generation 1 is not ready".to_owned(),
    };
    assert_eq!(failed.err(), Some(expected.clone()));
    assert_eq!(
        expected.to_string(),
        "the nodes were not ready after the reset, in 3 attempts; the last: node b of generation 1 is not ready"
    );
    assert_eq!(
        *events.borrow(),
        ["reset", "establish", "establish", "establish"]
    );
}

#[tokio::test]
async fn nodes_not_found_at_the_start_say_no_reset_ran_and_that_a_failed_reset_leaves_the_fleet_down()
 {
    let (events, generation) = (RefCell::new(Vec::new()), Cell::new(0));
    let mut nodes = Nodes::new(&events, &generation);
    nodes.never_ready = true;
    let failed = establish(&nodes, 3, NO_PACE).await;
    let expected = ResetError::NotFoundAtStart {
        attempts: 3,
        last: "node b of generation 0 is not ready".to_owned(),
    };
    assert_eq!(failed.err(), Some(expected.clone()));
    assert_eq!(
        expected.to_string(),
        "the nodes were not found at the start, in 3 attempts, before any reset ran; the last: node b of generation 0 is not ready; a reset that failed after it stopped the nodes leaves the fleet down"
    );
    assert_eq!(*events.borrow(), ["establish", "establish", "establish"]);
}

#[tokio::test]
async fn a_refusal_ends_the_reset_at_the_first_try_and_is_never_tried_again() {
    let (events, generation) = (RefCell::new(Vec::new()), Cell::new(0));
    let mut nodes = Nodes::new(&events, &generation);
    nodes.refuse = Some("node b is outside the support window");
    let failed = reset(
        &runner(&events, &generation, Ok(Some(0))),
        &nodes,
        5,
        NO_PACE,
    )
    .await;
    assert_eq!(
        failed.err(),
        Some(ResetError::Refused(
            "node b is outside the support window".to_owned()
        ))
    );
    assert_eq!(*events.borrow(), ["reset", "establish"]);
}

#[tokio::test]
async fn the_reset_runs_once_before_the_runs_of_a_benchmark_and_not_before_each_run() {
    let (events, generation) = (RefCell::new(Vec::new()), Cell::new(0));
    let (runner, nodes) = (
        runner(&events, &generation, Ok(Some(0))),
        Nodes::new(&events, &generation),
    );
    for benchmark in ["unary", "storm"] {
        let ran = benchmark_runs(&runner, &nodes, 5, NO_PACE, 3, async |_rig, run| {
            events.borrow_mut().push(format!("{benchmark} run {run}"));
            Ok::<usize, String>(run * 10)
        })
        .await
        .expect("the runs succeed");
        assert_eq!(ran, [10, 20, 30]);
    }
    assert_eq!(
        *events.borrow(),
        [
            "reset",
            "establish",
            "unary run 1",
            "unary run 2",
            "unary run 3",
            "reset",
            "establish",
            "storm run 1",
            "storm run 2",
            "storm run 3",
        ]
    );
}

#[tokio::test]
async fn after_each_reset_the_runs_are_made_on_the_nodes_the_reset_left_and_not_on_the_ones_before()
{
    let (events, generation) = (RefCell::new(Vec::new()), Cell::new(0));
    let (runner, mut nodes) = (
        runner(&events, &generation, Ok(Some(0))),
        Nodes::new(&events, &generation),
    );
    nodes.lag = 1;
    let mut endpoints_seen = Vec::new();
    for _benchmark in 0..3 {
        benchmark_runs(&runner, &nodes, 5, NO_PACE, 2, async |rig, _run| {
            endpoints_seen.push(rig.endpoints.join(","));
            Ok::<(), String>(())
        })
        .await
        .expect("the runs succeed");
    }
    assert_eq!(
        endpoints_seen,
        [
            "generation1-a,generation1-b,generation1-c",
            "generation1-a,generation1-b,generation1-c",
            "generation2-a,generation2-b,generation2-c",
            "generation2-a,generation2-b,generation2-c",
            "generation3-a,generation3-b,generation3-c",
            "generation3-a,generation3-b,generation3-c",
        ]
    );
}

#[tokio::test]
async fn a_failed_reset_means_no_run_of_the_benchmark_starts() {
    let (events, generation) = (RefCell::new(Vec::new()), Cell::new(0));
    let failed = benchmark_runs(
        &runner(&events, &generation, Ok(Some(3))),
        &Nodes::new(&events, &generation),
        5,
        NO_PACE,
        2,
        async |_rig, run| {
            events.borrow_mut().push(format!("run {run}"));
            Ok::<usize, String>(run)
        },
    )
    .await;
    assert_eq!(
        failed,
        Err(CadenceError::Reset(ResetError::Failed(Some(3))))
    );
    assert_eq!(*events.borrow(), ["reset"]);
}

#[tokio::test]
async fn a_run_that_fails_ends_the_benchmark_naming_the_run() {
    let (events, generation) = (RefCell::new(Vec::new()), Cell::new(0));
    let failed = benchmark_runs(
        &runner(&events, &generation, Ok(Some(0))),
        &Nodes::new(&events, &generation),
        5,
        NO_PACE,
        3,
        async |_rig, run| {
            events.borrow_mut().push(format!("run {run}"));
            if run == 2 {
                Err("the call failed".to_owned())
            } else {
                Ok(run)
            }
        },
    )
    .await;
    assert_eq!(
        failed,
        Err(CadenceError::Run {
            run: 2,
            error: "the call failed".to_owned()
        })
    );
    assert_eq!(*events.borrow(), ["reset", "establish", "run 1", "run 2"]);
}
