use std::cell::RefCell;

use super::{CadenceError, NotReady, Readiness, ResetError, ResetRunner, benchmark_runs, reset};

struct Runner<'a> {
    events: &'a RefCell<Vec<String>>,
    answer: Result<Option<i32>, String>,
}

impl ResetRunner for Runner<'_> {
    fn run(&self) -> impl Future<Output = Result<Option<i32>, String>> {
        self.events.borrow_mut().push("reset".to_owned());
        std::future::ready(self.answer.clone())
    }
}

struct Nodes<'a> {
    events: &'a RefCell<Vec<String>>,
    never_ready: Option<&'a str>,
}

impl Readiness for Nodes<'_> {
    fn until_ready(&self, node: &str) -> impl Future<Output = Result<(), NotReady>> {
        self.events.borrow_mut().push(format!("ready {node}"));
        std::future::ready(if self.never_ready == Some(node) {
            Err(NotReady)
        } else {
            Ok(())
        })
    }
}

fn names() -> Vec<String> {
    ["a", "b", "c"].map(str::to_owned).to_vec()
}

#[tokio::test]
async fn a_reset_runs_the_command_then_waits_for_every_node_in_order() {
    let events = RefCell::new(Vec::new());
    let runner = Runner {
        events: &events,
        answer: Ok(Some(0)),
    };
    let nodes = Nodes {
        events: &events,
        never_ready: None,
    };
    reset(&runner, &nodes, &names())
        .await
        .expect("the reset succeeds");
    assert_eq!(*events.borrow(), ["reset", "ready a", "ready b", "ready c"]);
}

#[tokio::test]
async fn a_command_that_exits_non_zero_stops_the_run_with_its_status_and_no_node_is_asked() {
    let events = RefCell::new(Vec::new());
    let runner = Runner {
        events: &events,
        answer: Ok(Some(7)),
    };
    let nodes = Nodes {
        events: &events,
        never_ready: None,
    };
    let failed = reset(&runner, &nodes, &names()).await;
    assert_eq!(failed, Err(ResetError::Failed(Some(7))));
    assert_eq!(
        ResetError::Failed(Some(7)).to_string(),
        "the reset command exited with status 7"
    );
    assert_eq!(*events.borrow(), ["reset"]);
}

#[tokio::test]
async fn a_command_ended_by_a_signal_is_a_failure_that_says_so() {
    let events = RefCell::new(Vec::new());
    let runner = Runner {
        events: &events,
        answer: Ok(None),
    };
    let nodes = Nodes {
        events: &events,
        never_ready: None,
    };
    assert_eq!(
        reset(&runner, &nodes, &names()).await,
        Err(ResetError::Failed(None))
    );
    assert_eq!(
        ResetError::Failed(None).to_string(),
        "the reset command was ended by a signal"
    );
}

#[tokio::test]
async fn a_command_that_cannot_be_started_is_a_failure_that_says_why() {
    let events = RefCell::new(Vec::new());
    let runner = Runner {
        events: &events,
        answer: Err("no such shell".to_owned()),
    };
    let nodes = Nodes {
        events: &events,
        never_ready: None,
    };
    let failed = reset(&runner, &nodes, &names()).await;
    assert_eq!(
        failed,
        Err(ResetError::NotStarted("no such shell".to_owned()))
    );
    assert_eq!(
        ResetError::NotStarted("no such shell".to_owned()).to_string(),
        "the reset command could not be started: no such shell"
    );
}

#[tokio::test]
async fn a_node_that_is_not_ready_after_the_reset_is_named_and_the_later_nodes_are_not_asked() {
    let events = RefCell::new(Vec::new());
    let runner = Runner {
        events: &events,
        answer: Ok(Some(0)),
    };
    let nodes = Nodes {
        events: &events,
        never_ready: Some("b"),
    };
    let failed = reset(&runner, &nodes, &names()).await;
    assert_eq!(failed, Err(ResetError::NotReady("b".to_owned())));
    assert_eq!(
        ResetError::NotReady("b".to_owned()).to_string(),
        "node b did not become ready after the reset"
    );
    assert_eq!(*events.borrow(), ["reset", "ready a", "ready b"]);
}

#[tokio::test]
async fn the_reset_runs_once_before_the_runs_of_a_benchmark_and_not_before_each_run() {
    let events = RefCell::new(Vec::new());
    let runner = Runner {
        events: &events,
        answer: Ok(Some(0)),
    };
    let nodes = Nodes {
        events: &events,
        never_ready: None,
    };
    let one_node = ["a".to_owned()];
    for benchmark in ["unary", "storm"] {
        let ran = benchmark_runs(&runner, &nodes, &one_node, 3, async |run| {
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
            "ready a",
            "unary run 1",
            "unary run 2",
            "unary run 3", //
            "reset",
            "ready a",
            "storm run 1",
            "storm run 2",
            "storm run 3",
        ]
    );
}

#[tokio::test]
async fn a_failed_reset_means_no_run_of_the_benchmark_starts() {
    let events = RefCell::new(Vec::new());
    let runner = Runner {
        events: &events,
        answer: Ok(Some(3)),
    };
    let nodes = Nodes {
        events: &events,
        never_ready: None,
    };
    let failed = benchmark_runs(&runner, &nodes, &names(), 2, async |run| {
        events.borrow_mut().push(format!("run {run}"));
        Ok::<usize, String>(run)
    })
    .await;
    assert_eq!(
        failed,
        Err(CadenceError::Reset(ResetError::Failed(Some(3))))
    );
    assert_eq!(*events.borrow(), ["reset"]);
}

#[tokio::test]
async fn a_run_that_fails_ends_the_benchmark_naming_the_run() {
    let events = RefCell::new(Vec::new());
    let runner = Runner {
        events: &events,
        answer: Ok(Some(0)),
    };
    let nodes = Nodes {
        events: &events,
        never_ready: None,
    };
    let failed = benchmark_runs(&runner, &nodes, &["a".to_owned()], 3, async |run| {
        events.borrow_mut().push(format!("run {run}"));
        if run == 2 {
            Err("the call failed".to_owned())
        } else {
            Ok(run)
        }
    })
    .await;
    assert_eq!(
        failed,
        Err(CadenceError::Run {
            run: 2,
            error: "the call failed".to_owned()
        })
    );
    assert_eq!(*events.borrow(), ["reset", "ready a", "run 1", "run 2"]);
}
