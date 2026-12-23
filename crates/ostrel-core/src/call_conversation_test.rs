use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ostrel_config::ListenerKind;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    BranchResult, Executed, Outcome, OutcomeCode, Progress, RejectReason,
};
use ostrel_values::Ts;

use super::*;
use crate::attachments::CallRefused;
use crate::cancellation::CancelResult;
use crate::drain::Drain;
use crate::test_support::{calling_client, unused_calls};

const KEEPALIVE: Duration = Duration::from_secs(10);
const LONG: Duration = Duration::from_hours(1);

#[derive(Debug, Clone, PartialEq)]
enum Event {
    Branch(String),
    Progress(Progress),
    Keepalive,
    Finished(Outcome),
    Refused(Outcome),
    Moved,
    ItemsNotForwarded,
}

/// A party that records what it is sent, and sends what the test queued and then nothing.
struct Link {
    events: Arc<Mutex<Vec<Event>>>,
    asked: VecDeque<Asked<()>>,
    /// What the party asks later, as the test sends it while the conversation reads.
    asked_later: Option<tokio::sync::mpsc::UnboundedReceiver<Asked<()>>>,
    streaming: bool,
    drained: Drained,
    open_for: usize,
    forwarded: Vec<Cause>,
    ended_by_node: bool,
}

impl Link {
    fn new() -> (Self, Arc<Mutex<Vec<Event>>>) {
        let events = Arc::new(Mutex::new(Vec::new()));
        (
            Self {
                events: Arc::clone(&events),
                asked: VecDeque::new(),
                asked_later: None,
                streaming: false,
                drained: Drained::Complete,
                open_for: usize::MAX,
                forwarded: Vec::new(),
                ended_by_node: false,
            },
            events,
        )
    }

    fn record(&mut self, event: Event) -> Open {
        self.events.lock().expect("the events lock").push(event);
        if self.open_for == 0 {
            return Open::No;
        }
        self.open_for -= 1;
        Open::Yes
    }
}

impl BranchSink for Link {
    fn branch(&mut self, result: BranchResult) -> impl Future<Output = Open> + Send {
        std::future::ready(self.record(Event::Branch(result.group)))
    }
}

impl PartyLink for Link {
    type Other = ();

    fn progress(&mut self, report: Progress) -> impl Future<Output = Open> + Send {
        std::future::ready(self.record(Event::Progress(report)))
    }

    fn keepalive(&mut self) -> impl Future<Output = Open> + Send {
        std::future::ready(self.record(Event::Keepalive))
    }

    async fn end_finished(&mut self, finished: Finished) {
        self.record(Event::Finished(finished.outcome));
    }

    async fn end_refused(&mut self, outcome: Outcome) {
        self.record(Event::Refused(outcome));
    }

    async fn end_moved(&mut self) {
        self.record(Event::Moved);
    }

    async fn end_items_not_forwarded(&mut self) {
        self.record(Event::ItemsNotForwarded);
    }

    async fn next_asked(&mut self) -> Asked<()> {
        match self.asked.pop_front() {
            Some(asked) => asked,
            None => match self.asked_later.as_mut() {
                Some(later) => match later.recv().await {
                    Some(asked) => asked,
                    None => std::future::pending().await,
                },
                None => std::future::pending().await,
            },
        }
    }

    fn answer_other(&mut self, (): ()) -> impl Future<Output = Answered> + Send {
        std::future::ready(Answered::Go)
    }

    fn streaming(&self) -> bool {
        self.streaming
    }

    fn forward_stream(&mut self, cause: Cause) -> impl Future<Output = Open> + Send {
        self.forwarded.push(cause);
        std::future::ready(Open::Yes)
    }

    fn stream_polls(&self) -> bool {
        false
    }

    fn call_ended_by_node(&self) -> bool {
        self.ended_by_node
    }

    fn drain_stream(&mut self) -> impl Future<Output = Drained> + Send {
        std::future::ready(self.drained)
    }
}

fn ok() -> Outcome {
    Outcome {
        code: OutcomeCode::Ok.into(),
        executed: Executed::Yes.into(),
        attempts: 1,
        ..Outcome::default()
    }
}

fn finished(branches: Vec<BranchResult>) -> Finished {
    Finished {
        outcome: ok(),
        response: "the response".into(),
        branches,
    }
}

fn branch(group: &str) -> BranchResult {
    BranchResult {
        group: group.to_owned(),
        ..BranchResult::default()
    }
}

fn deadline() -> Ts {
    Ts::try_from(1_800_000_030_000_000).expect("an instant")
}

/// A poll that answers each read in turn, and then the last of the answers again.
fn polling(answers: Vec<Waiting>) -> crate::call_use_cases::PollAttachment {
    let answers = Arc::new(Mutex::new(VecDeque::from(answers)));
    Arc::new(move |_| {
        let answers = Arc::clone(&answers);
        Box::pin(async move {
            let mut answers = answers.lock().expect("the answers lock");
            let next = if answers.len() > 1 {
                answers.pop_front()
            } else {
                answers.front().map(|only| match only {
                    Waiting::Poll { after } => Waiting::Poll { after: *after },
                    Waiting::Answered(finished) => Waiting::Answered(finished.clone()),
                })
            };
            Ok(next.expect("an answer is programmed"))
        })
    })
}

async fn converse_with(
    calls: &CallUseCases,
    drain: &Drain,
    link: &mut Link,
    call_id: CallId,
    frames: (BranchFrames, ProgressFrames),
) {
    converse_every(KEEPALIVE, calls, drain, link, call_id, frames).await;
}

async fn converse_every(
    keepalive_interval: Duration,
    calls: &CallUseCases,
    drain: &Drain,
    link: &mut Link,
    call_id: CallId,
    frames: (BranchFrames, ProgressFrames),
) {
    let waits = Waits::on_runtime();
    converse_until_settled(
        Seams {
            calls,
            waits: &waits,
            drain: &drain.signal(),
            keepalive_interval,
            surface: ListenerKind::Http,
        },
        &calling_client(),
        Attachment::new(call_id, deadline()),
        CallRole::MadeTheCall,
        frames,
        link,
    )
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_call_that_finished_is_the_last_thing_its_party_is_sent() {
    let call_id = CallId::generate();
    let mut calls = unused_calls();
    calls.poll = polling(vec![Waiting::Answered(finished(Vec::new()))]);
    let (mut link, events) = Link::new();

    converse_with(
        &calls,
        &Drain::new(),
        &mut link,
        call_id,
        (BranchFrames::Declined, ProgressFrames::Declined),
    )
    .await;

    assert_eq!(*events.lock().unwrap(), vec![Event::Finished(ok())]);
}

#[tokio::test(start_paused = true)]
async fn the_branches_a_read_owes_are_sent_in_order_before_the_final_result() {
    let call_id = CallId::generate();
    let mut calls = unused_calls();
    calls.poll_branches = Arc::new(|_, given| {
        Box::pin(async move {
            assert!(given.is_empty(), "a first read has given no branch");
            Ok(Polled {
                branches: vec![branch("east"), branch("west")],
                waiting: Waiting::Answered(finished(vec![branch("east"), branch("west")])),
                progress: None,
            })
        })
    });
    let (mut link, events) = Link::new();

    converse_with(
        &calls,
        &Drain::new(),
        &mut link,
        call_id,
        (BranchFrames::Wanted, ProgressFrames::Declined),
    )
    .await;

    assert_eq!(
        *events.lock().unwrap(),
        vec![
            Event::Branch("east".to_owned()),
            Event::Branch("west".to_owned()),
            Event::Finished(ok()),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_party_that_cannot_be_reached_for_a_branch_is_sent_nothing_after_it() {
    let call_id = CallId::generate();
    let mut calls = unused_calls();
    calls.poll_branches = Arc::new(|_, _| {
        Box::pin(async {
            Ok(Polled {
                branches: vec![branch("east"), branch("west")],
                waiting: Waiting::Answered(finished(Vec::new())),
                progress: None,
            })
        })
    });
    let (mut link, events) = Link::new();
    link.open_for = 0;

    converse_with(
        &calls,
        &Drain::new(),
        &mut link,
        call_id,
        (BranchFrames::Wanted, ProgressFrames::Declined),
    )
    .await;

    assert_eq!(
        *events.lock().unwrap(),
        vec![Event::Branch("east".to_owned())],
        "the second branch and the final result are not sent to a party that left"
    );
}

#[tokio::test(start_paused = true)]
async fn a_refused_read_ends_the_conversation_with_the_outcome_of_the_refusal() {
    let call_id = CallId::generate();
    let mut calls = unused_calls();
    calls.poll = Arc::new(move |_| Box::pin(async move { Err(CallRefused::NotFound { call_id }) }));
    let (mut link, events) = Link::new();

    converse_with(
        &calls,
        &Drain::new(),
        &mut link,
        call_id,
        (BranchFrames::Declined, ProgressFrames::Declined),
    )
    .await;

    let events = events.lock().unwrap();
    let [Event::Refused(outcome)] = events.as_slice() else {
        panic!("a refused read ends with its outcome alone, not {events:?}");
    };
    assert_eq!(outcome.reject_reason(), RejectReason::NotFound);
}

#[tokio::test(start_paused = true)]
async fn the_items_a_responder_wrote_that_were_not_all_read_end_the_call_without_its_result() {
    let call_id = CallId::generate();
    let mut calls = unused_calls();
    calls.poll = polling(vec![Waiting::Answered(finished(Vec::new()))]);
    let (mut link, events) = Link::new();
    link.streaming = true;
    link.drained = Drained::Incomplete;

    converse_with(
        &calls,
        &Drain::new(),
        &mut link,
        call_id,
        (BranchFrames::Declined, ProgressFrames::Declined),
    )
    .await;

    assert_eq!(*events.lock().unwrap(), vec![Event::ItemsNotForwarded]);
}

#[tokio::test(start_paused = true)]
async fn a_party_that_cancels_has_its_cancel_asked_of_the_node_and_the_call_read_again() {
    let call_id = CallId::generate();
    let asked_to_cancel = Arc::new(Mutex::new(Vec::new()));
    let mut calls = unused_calls();
    calls.poll = polling(vec![
        Waiting::Poll { after: LONG },
        Waiting::Poll { after: LONG },
        Waiting::Answered(finished(Vec::new())),
    ]);
    let seen = Arc::clone(&asked_to_cancel);
    calls.cancel = Arc::new(move |party, id, reason, role, surface| {
        seen.lock().expect("the cancels lock").push((
            party.client.id,
            id,
            reason.into_string(),
            role,
            surface,
        ));
        Box::pin(async { Ok(CancelResult::NotFound) })
    });
    let (mut link, events) = Link::new();
    link.asked.push_back(Asked::Cancel(
        CancelReason::try_from("changed my mind".to_owned()).expect("a reason"),
    ));

    converse_with(
        &calls,
        &Drain::new(),
        &mut link,
        call_id,
        (BranchFrames::Declined, ProgressFrames::Declined),
    )
    .await;

    assert_eq!(
        *asked_to_cancel.lock().unwrap(),
        vec![(
            calling_client().client.id,
            call_id,
            "changed my mind".to_owned(),
            CallRole::MadeTheCall,
            ListenerKind::Http
        )]
    );
    assert_eq!(
        *events.lock().unwrap(),
        vec![Event::Finished(ok())],
        "the read the cancel asks for finds the call finished, which the party is sent"
    );
}

#[tokio::test(start_paused = true)]
async fn a_node_that_drains_moves_a_party_that_has_no_stream() {
    let call_id = CallId::generate();
    let mut calls = unused_calls();
    calls.poll = polling(vec![Waiting::Poll { after: LONG }]);
    let drain = Drain::new();
    drain.start();
    let (mut link, events) = Link::new();

    converse_with(
        &calls,
        &drain,
        &mut link,
        call_id,
        (BranchFrames::Declined, ProgressFrames::Declined),
    )
    .await;

    assert_eq!(*events.lock().unwrap(), vec![Event::Moved]);
}

#[tokio::test(start_paused = true)]
async fn a_node_that_drains_leaves_a_party_with_a_stream_to_its_stream() {
    let call_id = CallId::generate();
    let mut calls = unused_calls();
    calls.poll = polling(vec![Waiting::Poll { after: LONG }]);
    let drain = Drain::new();
    drain.start();
    let (mut link, events) = Link::new();
    link.streaming = true;
    link.open_for = 1;
    calls.cancel_unruled = Arc::new(|_, _, _| Box::pin(async { Ok(CancelResult::NotFound) }));

    converse_with(
        &calls,
        &drain,
        &mut link,
        call_id,
        (BranchFrames::Declined, ProgressFrames::Declined),
    )
    .await;

    assert_eq!(
        *events.lock().unwrap(),
        vec![Event::Keepalive, Event::Keepalive],
        "the party with a stream is sent a keepalive after the drain, not a move, until it is out of reach"
    );
}

#[tokio::test(start_paused = true)]
async fn an_open_conversation_is_kept_alive_each_interval() {
    let call_id = CallId::generate();
    let mut calls = unused_calls();
    calls.poll = polling(vec![Waiting::Poll { after: LONG }]);
    let (mut link, events) = Link::new();
    link.open_for = 2;
    let started = tokio::time::Instant::now();

    converse_with(
        &calls,
        &Drain::new(),
        &mut link,
        call_id,
        (BranchFrames::Declined, ProgressFrames::Declined),
    )
    .await;

    assert_eq!(
        *events.lock().unwrap(),
        vec![Event::Keepalive, Event::Keepalive, Event::Keepalive]
    );
    assert_eq!(
        started.elapsed(),
        KEEPALIVE * 3,
        "each keepalive is sent one interval after the last, the first one after the start"
    );
}

#[tokio::test(start_paused = true)]
async fn a_streaming_caller_that_leaves_has_its_call_cancelled_as_detached() {
    let call_id = CallId::generate();
    let cancelled = Arc::new(Mutex::new(Vec::new()));
    let mut calls = unused_calls();
    calls.poll = polling(vec![Waiting::Poll { after: LONG }]);
    let seen = Arc::clone(&cancelled);
    calls.cancel_unruled = Arc::new(move |id, client, reason| {
        seen.lock()
            .expect("the cancels lock")
            .push((id, client, reason.into_string()));
        Box::pin(async { Ok(CancelResult::NotFound) })
    });
    let (mut link, _events) = Link::new();
    link.streaming = true;
    link.asked.push_back(Asked::Gone);

    converse_with(
        &calls,
        &Drain::new(),
        &mut link,
        call_id,
        (BranchFrames::Declined, ProgressFrames::Declined),
    )
    .await;

    assert_eq!(
        *cancelled.lock().unwrap(),
        vec![(
            call_id,
            calling_client().client.id,
            "CALLER_DETACHED".to_owned()
        )]
    );
}

/// A streaming caller that leaves while the node drains or does not, as `draining` says, and the cancels asked of
/// the node meanwhile.
async fn streaming_caller_leaves(draining: bool) -> (CallId, Vec<(CallId, String, String)>) {
    let call_id = CallId::generate();
    let cancelled = Arc::new(Mutex::new(Vec::new()));
    let mut calls = unused_calls();
    calls.poll = polling(vec![Waiting::Poll { after: LONG }]);
    let seen = Arc::clone(&cancelled);
    calls.cancel_unruled = Arc::new(move |id, client, reason| {
        seen.lock()
            .expect("the cancels lock")
            .push((id, client, reason.into_string()));
        Box::pin(async { Ok(CancelResult::NotFound) })
    });
    let (mut link, _events) = Link::new();
    link.streaming = true;
    link.asked.push_back(Asked::Gone);
    let drain = Drain::new();
    if draining {
        drain.start();
    }
    let waits = Waits::on_runtime();
    converse_until_settled(
        Seams {
            calls: &calls,
            waits: &waits,
            drain: &drain.signal(),
            keepalive_interval: KEEPALIVE,
            surface: ListenerKind::Grpc,
        },
        &calling_client(),
        Attachment::new(call_id, deadline()),
        CallRole::MadeTheCall,
        (BranchFrames::Declined, ProgressFrames::Declined),
        &mut link,
    )
    .await;
    let asked = cancelled.lock().unwrap().clone();
    (call_id, asked)
}

#[tokio::test(start_paused = true)]
async fn a_streaming_caller_that_leaves_a_draining_node_leaves_its_call_running() {
    let (_call_id, cancelled) = streaming_caller_leaves(true).await;

    assert_eq!(cancelled, Vec::new());
}

#[tokio::test(start_paused = true)]
async fn a_streaming_caller_that_leaves_a_node_that_is_not_draining_has_its_call_cancelled() {
    let (call_id, cancelled) = streaming_caller_leaves(false).await;

    assert_eq!(
        cancelled,
        vec![(
            call_id,
            calling_client().client.id,
            "CALLER_DETACHED".to_owned()
        )]
    );
}

#[tokio::test(start_paused = true)]
async fn a_caller_with_no_stream_that_leaves_leaves_its_call_running() {
    let call_id = CallId::generate();
    let mut calls = unused_calls();
    calls.poll = polling(vec![Waiting::Poll { after: LONG }]);
    let (mut link, events) = Link::new();
    link.asked.push_back(Asked::Gone);

    converse_with(
        &calls,
        &Drain::new(),
        &mut link,
        call_id,
        (BranchFrames::Declined, ProgressFrames::Declined),
    )
    .await;

    assert!(
        events.lock().unwrap().is_empty(),
        "nothing is sent to a party that left, and no unruled cancel is asked (the use case would panic)"
    );
}

fn watching(events: Vec<ostrel_backend::types::Event>) -> crate::call_use_cases::WatchCall {
    Arc::new(move |call_id| {
        let events = events.clone();
        Box::pin(async move {
            CallWatch::from_events(call_id, Box::pin(futures_util::stream::iter(events)))
        })
    })
}

fn the_call_changed(call_id: CallId) -> ostrel_backend::types::Event {
    ostrel_backend::types::Event::CallChanged {
        call_id,
        state: ostrel_backend::types::CallState::Completed,
    }
}

fn the_stream_moved(call_id: CallId) -> ostrel_backend::types::Event {
    ostrel_backend::types::Event::StreamActivity {
        stream: ostrel_backend::types::StreamRef {
            call_id,
            direction: ostrel_backend::types::StreamDirection::Down,
        },
    }
}

/// A poll that records when each read was made, and answers each read in turn, the last answer again.
fn polling_at(
    answers: Vec<Waiting>,
    reads: &Arc<Mutex<Vec<tokio::time::Instant>>>,
) -> crate::call_use_cases::PollAttachment {
    let answered = polling(answers);
    let reads = Arc::clone(reads);
    Arc::new(move |attachment| {
        reads
            .lock()
            .expect("the reads lock")
            .push(tokio::time::Instant::now());
        answered(attachment)
    })
}

#[tokio::test(start_paused = true)]
async fn a_call_that_already_has_its_outcome_is_answered_while_its_watch_is_still_opening() {
    let call_id = CallId::generate();
    let mut calls = unused_calls();
    calls.poll = polling(vec![Waiting::Answered(finished(Vec::new()))]);
    calls.watch = Arc::new(|_| Box::pin(std::future::pending()));
    let (mut link, events) = Link::new();

    tokio::time::timeout(
        Duration::from_secs(60),
        converse_with(
            &calls,
            &Drain::new(),
            &mut link,
            call_id,
            (BranchFrames::Declined, ProgressFrames::Declined),
        ),
    )
    .await
    .expect("the answer that is already there waits for no watch");

    assert_eq!(*events.lock().unwrap(), vec![Event::Finished(ok())]);
}

#[tokio::test(start_paused = true)]
async fn a_change_of_the_call_reads_it_again_at_once_and_not_at_the_next_poll() {
    let call_id = CallId::generate();
    let reads = Arc::new(Mutex::new(Vec::new()));
    let mut calls = unused_calls();
    calls.poll = polling_at(
        vec![
            Waiting::Poll { after: LONG },
            Waiting::Poll { after: LONG },
            Waiting::Answered(finished(Vec::new())),
        ],
        &reads,
    );
    calls.watch = watching(vec![the_call_changed(call_id)]);
    let (mut link, events) = Link::new();
    let started = tokio::time::Instant::now();

    converse_every(
        LONG * 2,
        &calls,
        &Drain::new(),
        &mut link,
        call_id,
        (BranchFrames::Declined, ProgressFrames::Declined),
    )
    .await;

    assert_eq!(*events.lock().unwrap(), vec![Event::Finished(ok())]);
    assert_eq!(reads.lock().unwrap().len(), 3);
    assert_eq!(
        started.elapsed(),
        Duration::ZERO,
        "the third read is the change's, not the poll's, which was an hour away"
    );
}

#[tokio::test(start_paused = true)]
async fn activity_on_the_stream_of_the_call_forwards_the_stream_and_reads_nothing() {
    let call_id = CallId::generate();
    let reads = Arc::new(Mutex::new(Vec::new()));
    let mut calls = unused_calls();
    calls.poll = polling_at(
        vec![
            Waiting::Poll { after: LONG },
            Waiting::Poll { after: LONG },
            Waiting::Answered(finished(Vec::new())),
        ],
        &reads,
    );
    calls.watch = watching(vec![the_stream_moved(call_id)]);
    let (mut link, events) = Link::new();
    link.streaming = true;
    let started = tokio::time::Instant::now();

    converse_every(
        LONG * 2,
        &calls,
        &Drain::new(),
        &mut link,
        call_id,
        (BranchFrames::Declined, ProgressFrames::Declined),
    )
    .await;

    assert_eq!(*events.lock().unwrap(), vec![Event::Finished(ok())]);
    assert_eq!(
        link.forwarded,
        vec![Cause::Woken, Cause::Woken],
        "the stream is forwarded once at the start and once for the activity"
    );
    assert_eq!(
        started.elapsed(),
        LONG,
        "the activity of a stream leaves the call to its poll"
    );
}

#[tokio::test(start_paused = true)]
async fn a_keepalive_reads_the_call_again_without_waiting_for_the_poll() {
    let call_id = CallId::generate();
    let mut calls = unused_calls();
    calls.poll = polling(vec![
        Waiting::Poll { after: LONG },
        Waiting::Poll { after: LONG },
        Waiting::Answered(finished(Vec::new())),
    ]);
    let (mut link, events) = Link::new();
    let started = tokio::time::Instant::now();

    converse_with(
        &calls,
        &Drain::new(),
        &mut link,
        call_id,
        (BranchFrames::Declined, ProgressFrames::Declined),
    )
    .await;

    assert_eq!(
        *events.lock().unwrap(),
        vec![Event::Keepalive, Event::Finished(ok())]
    );
    assert_eq!(
        started.elapsed(),
        KEEPALIVE,
        "the keepalive wakes a read, so the poll an hour away is not waited for"
    );
}

fn report(percent: u32) -> Progress {
    Progress {
        percent: Some(percent),
        message: String::new(),
        at: None,
    }
}

fn read_at(report: Progress, micros_after_start: i64) -> Reported {
    Reported {
        report,
        read_at: Ts::try_from(1_800_000_000_000_000 + micros_after_start).expect("an instant"),
    }
}

fn polled_with(progress: Reported, waiting: Waiting) -> Polled {
    Polled {
        branches: Vec::new(),
        waiting,
        progress: Some(progress),
    }
}

fn progress_polling(
    answers: Vec<Polled>,
    reads: &Arc<Mutex<Vec<tokio::time::Instant>>>,
) -> crate::call_use_cases::PollAttachmentWithProgress {
    let answers = Arc::new(Mutex::new(VecDeque::from(answers)));
    let reads = Arc::clone(reads);
    Arc::new(move |_| {
        reads
            .lock()
            .expect("the reads lock")
            .push(tokio::time::Instant::now());
        let answers = Arc::clone(&answers);
        Box::pin(async move {
            let mut answers = answers.lock().expect("the answers lock");
            let next = if answers.len() > 1 {
                answers.pop_front()
            } else {
                answers.front().cloned()
            };
            Ok(next.expect("an answer is programmed"))
        })
    })
}

#[tokio::test(start_paused = true)]
async fn a_party_that_is_sent_progress_is_sent_each_report_once_before_the_final_result() {
    let call_id = CallId::generate();
    let reads = Arc::new(Mutex::new(Vec::new()));
    let mut calls = unused_calls();
    calls.poll_progress = progress_polling(
        vec![
            polled_with(read_at(report(40), 0), Waiting::Poll { after: LONG }),
            polled_with(read_at(report(40), 0), Waiting::Poll { after: LONG }),
            Polled {
                branches: Vec::new(),
                waiting: Waiting::Answered(finished(Vec::new())),
                progress: Some(read_at(report(40), 0)),
            },
        ],
        &reads,
    );
    let (mut link, events) = Link::new();

    converse_with(
        &calls,
        &Drain::new(),
        &mut link,
        call_id,
        (BranchFrames::Declined, ProgressFrames::Wanted),
    )
    .await;

    assert_eq!(
        *events.lock().unwrap(),
        vec![
            Event::Progress(report(40)),
            Event::Keepalive,
            Event::Finished(ok())
        ],
        "the same report read again is not sent again"
    );
}

#[tokio::test(start_paused = true)]
async fn a_report_that_changed_inside_the_window_is_held_and_read_again_when_the_window_opens() {
    let call_id = CallId::generate();
    let reads = Arc::new(Mutex::new(Vec::new()));
    let mut calls = unused_calls();
    calls.poll_progress = progress_polling(
        vec![
            polled_with(read_at(report(10), 0), Waiting::Poll { after: LONG }),
            polled_with(read_at(report(20), 200_000), Waiting::Poll { after: LONG }),
            polled_with(
                read_at(report(20), 1_000_000),
                Waiting::Poll { after: LONG },
            ),
            Polled {
                branches: Vec::new(),
                waiting: Waiting::Answered(finished(Vec::new())),
                progress: None,
            },
        ],
        &reads,
    );
    let (mut link, events) = Link::new();
    link.open_for = 3;

    converse_every(
        LONG * 2,
        &calls,
        &Drain::new(),
        &mut link,
        call_id,
        (BranchFrames::Declined, ProgressFrames::Wanted),
    )
    .await;

    assert_eq!(
        *events.lock().unwrap(),
        vec![
            Event::Progress(report(10)),
            Event::Progress(report(20)),
            Event::Finished(ok())
        ],
        "the second report is sent once the window of the first has passed"
    );
    let reads = reads.lock().unwrap();
    assert_eq!(
        reads[2] - reads[1],
        Duration::from_millis(800),
        "the read after a held report is made when its window opens, not at the poll an hour away"
    );
}

/// What a party that cannot be reached for the first thing it is sent does to its call: the cancels asked of the
/// node once the conversation ended.
async fn unreachable_at_the_first_write(
    streaming: bool,
    write: FirstWrite,
) -> (CallId, Vec<(CallId, String, String)>) {
    let call_id = CallId::generate();
    let cancelled = Arc::new(Mutex::new(Vec::new()));
    let mut calls = unused_calls();
    let seen = Arc::clone(&cancelled);
    calls.cancel_unruled = Arc::new(move |id, client, reason| {
        seen.lock()
            .expect("the cancels lock")
            .push((id, client, reason.into_string()));
        Box::pin(async { Ok(CancelResult::NotFound) })
    });
    let frames = match write {
        FirstWrite::Progress => {
            let reads = Arc::new(Mutex::new(Vec::new()));
            calls.poll_progress = progress_polling(
                vec![polled_with(
                    read_at(report(40), 0),
                    Waiting::Poll { after: LONG },
                )],
                &reads,
            );
            (BranchFrames::Declined, ProgressFrames::Wanted)
        }
        FirstWrite::Branch => {
            calls.poll_branches = Arc::new(|_, _| {
                Box::pin(async {
                    Ok(Polled {
                        branches: vec![branch("east")],
                        waiting: Waiting::Poll { after: LONG },
                        progress: None,
                    })
                })
            });
            (BranchFrames::Wanted, ProgressFrames::Declined)
        }
    };
    let (mut link, _events) = Link::new();
    link.streaming = streaming;
    link.open_for = 0;
    converse_with(&calls, &Drain::new(), &mut link, call_id, frames).await;
    let asked = cancelled.lock().unwrap().clone();
    (call_id, asked)
}

#[derive(Clone, Copy)]
enum FirstWrite {
    Progress,
    Branch,
}

fn detached(call_id: CallId) -> Vec<(CallId, String, String)> {
    vec![(
        call_id,
        calling_client().client.id,
        "CALLER_DETACHED".to_owned(),
    )]
}

#[tokio::test(start_paused = true)]
async fn a_streaming_caller_first_found_gone_by_a_progress_report_has_its_call_cancelled_as_detached()
 {
    let (call_id, cancelled) = unreachable_at_the_first_write(true, FirstWrite::Progress).await;

    assert_eq!(cancelled, detached(call_id));
}

#[tokio::test(start_paused = true)]
async fn a_streaming_caller_first_found_gone_by_a_branch_has_its_call_cancelled_as_detached() {
    let (call_id, cancelled) = unreachable_at_the_first_write(true, FirstWrite::Branch).await;

    assert_eq!(cancelled, detached(call_id));
}

#[tokio::test(start_paused = true)]
async fn a_caller_with_no_stream_first_found_gone_by_a_progress_report_leaves_its_call_running() {
    let (_call_id, cancelled) = unreachable_at_the_first_write(false, FirstWrite::Progress).await;

    assert_eq!(cancelled, Vec::new());
}

#[tokio::test(start_paused = true)]
async fn a_caller_with_no_stream_first_found_gone_by_a_branch_leaves_its_call_running() {
    let (_call_id, cancelled) = unreachable_at_the_first_write(false, FirstWrite::Branch).await;

    assert_eq!(cancelled, Vec::new());
}

#[tokio::test(start_paused = true)]
async fn a_streaming_caller_found_gone_after_the_node_ended_its_call_has_nothing_to_cancel() {
    let call_id = CallId::generate();
    let mut calls = unused_calls();
    calls.poll = polling(vec![Waiting::Poll { after: LONG }]);
    let (mut link, _events) = Link::new();
    link.streaming = true;
    link.ended_by_node = true;
    link.asked.push_back(Asked::Gone);

    converse_with(
        &calls,
        &Drain::new(),
        &mut link,
        call_id,
        (BranchFrames::Declined, ProgressFrames::Declined),
    )
    .await;
}

async fn departed_caller_cancelled(draining: bool) -> Vec<String> {
    let call_id = CallId::generate();
    let cancelled = Arc::new(Mutex::new(Vec::new()));
    let mut calls = unused_calls();
    let seen = Arc::clone(&cancelled);
    calls.cancel_unruled = Arc::new(move |_, _, reason| {
        seen.lock()
            .expect("the cancels lock")
            .push(reason.into_string());
        Box::pin(async { Ok(CancelResult::NotFound) })
    });
    let drain = Drain::new();
    if draining {
        drain.start();
    }
    let waits = Waits::on_runtime();
    cancel_departed_caller(
        Seams {
            calls: &calls,
            waits: &waits,
            drain: &drain.signal(),
            keepalive_interval: KEEPALIVE,
            surface: ListenerKind::Grpc,
        },
        &calling_client(),
        call_id,
    )
    .await;
    cancelled.lock().unwrap().clone()
}

#[tokio::test(start_paused = true)]
async fn a_departed_caller_found_while_the_node_drains_has_nothing_cancelled() {
    assert_eq!(departed_caller_cancelled(true).await, Vec::<String>::new());
}

#[tokio::test(start_paused = true)]
async fn a_departed_caller_found_while_the_node_does_not_drain_has_its_call_cancelled_as_detached()
{
    assert_eq!(
        departed_caller_cancelled(false).await,
        vec!["CALLER_DETACHED".to_owned()]
    );
}

#[tokio::test(start_paused = true)]
async fn a_call_that_ends_by_its_poll_is_answered_while_its_watch_is_still_opening() {
    let call_id = CallId::generate();
    let reads = Arc::new(Mutex::new(Vec::new()));
    let mut calls = unused_calls();
    calls.poll = polling_at(
        vec![
            Waiting::Poll {
                after: Duration::from_secs(5),
            },
            Waiting::Answered(finished(Vec::new())),
        ],
        &reads,
    );
    calls.watch = Arc::new(|_| Box::pin(std::future::pending()));
    let (mut link, events) = Link::new();
    let started = tokio::time::Instant::now();

    tokio::time::timeout(
        Duration::from_secs(60),
        converse_every(
            LONG * 2,
            &calls,
            &Drain::new(),
            &mut link,
            call_id,
            (BranchFrames::Declined, ProgressFrames::Declined),
        ),
    )
    .await
    .expect("a call that is not over waits for its watch to open no longer than its poll");

    assert_eq!(*events.lock().unwrap(), vec![Event::Finished(ok())]);
    assert_eq!(started.elapsed(), Duration::from_secs(5));
}

#[tokio::test(start_paused = true)]
async fn a_watch_that_opens_late_reads_the_call_again_the_moment_it_opens() {
    let call_id = CallId::generate();
    let reads = Arc::new(Mutex::new(Vec::new()));
    let mut calls = unused_calls();
    calls.poll = polling_at(
        vec![
            Waiting::Poll { after: LONG },
            Waiting::Answered(finished(Vec::new())),
        ],
        &reads,
    );
    calls.watch = Arc::new(|call_id| {
        Box::pin(async move {
            tokio::time::sleep(Duration::from_secs(2)).await;
            CallWatch::unwatched(call_id)
        })
    });
    let (mut link, events) = Link::new();
    let started = tokio::time::Instant::now();

    converse_every(
        LONG * 2,
        &calls,
        &Drain::new(),
        &mut link,
        call_id,
        (BranchFrames::Declined, ProgressFrames::Declined),
    )
    .await;

    assert_eq!(*events.lock().unwrap(), vec![Event::Finished(ok())]);
    assert_eq!(reads.lock().unwrap().len(), 2);
    assert_eq!(
        started.elapsed(),
        Duration::from_secs(2),
        "the change between the first read and the open watch is read when the watch opens"
    );
}

#[tokio::test(start_paused = true)]
async fn a_watch_that_opens_late_forwards_the_stream_of_the_call_the_moment_it_opens() {
    let call_id = CallId::generate();
    let reads = Arc::new(Mutex::new(Vec::new()));
    let mut calls = unused_calls();
    calls.poll = polling_at(
        vec![
            Waiting::Poll { after: LONG },
            Waiting::Answered(finished(Vec::new())),
        ],
        &reads,
    );
    calls.watch = Arc::new(|call_id| {
        Box::pin(async move {
            tokio::time::sleep(Duration::from_secs(2)).await;
            CallWatch::unwatched(call_id)
        })
    });
    let (mut link, events) = Link::new();
    link.streaming = true;
    let started = tokio::time::Instant::now();

    converse_every(
        LONG * 2,
        &calls,
        &Drain::new(),
        &mut link,
        call_id,
        (BranchFrames::Declined, ProgressFrames::Declined),
    )
    .await;

    assert_eq!(*events.lock().unwrap(), vec![Event::Finished(ok())]);
    assert_eq!(
        link.forwarded,
        vec![Cause::Woken, Cause::Woken],
        "an item written before the subscription was open is forwarded when it opens, as no wake will tell of it"
    );
    assert_eq!(started.elapsed(), Duration::from_secs(2));
}

/// What the notifications of the call tell a conversation, as a test sends them while it reads.
#[derive(Clone)]
struct Notices {
    sender: tokio::sync::mpsc::UnboundedSender<ostrel_backend::types::Event>,
    receiver:
        Arc<Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<ostrel_backend::types::Event>>>>,
}

impl Notices {
    fn new() -> Self {
        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
        Self {
            sender,
            receiver: Arc::new(Mutex::new(Some(receiver))),
        }
    }

    fn send(&self, event: ostrel_backend::types::Event) {
        self.sender.send(event).expect("the watch is open");
    }

    /// A watch of the call that stays open, and says what is sent here.
    fn watch(&self) -> crate::call_use_cases::WatchCall {
        let receiver = Arc::clone(&self.receiver);
        Arc::new(move |call_id| {
            let receiver = receiver
                .lock()
                .expect("the receiver lock")
                .take()
                .expect("one watch is opened");
            Box::pin(async move {
                let events = futures_util::stream::unfold(receiver, |mut receiver| async move {
                    receiver.recv().await.map(|event| (event, receiver))
                });
                CallWatch::from_events(call_id, Box::pin(events))
            })
        })
    }
}

/// The reads a conversation made: how many idle reads each was told of, and when.
type Reads = Arc<Mutex<Vec<(u32, Duration)>>>;

/// A poll that records each read, says `after` to each, answers the read numbered `answer_at` (from zero) with
/// the result, and runs `on_read` with the number of each read as it is made.
fn idling(
    after: Duration,
    answer_at: usize,
    reads: &Reads,
    on_read: impl Fn(usize) + Send + Sync + 'static,
) -> crate::call_use_cases::PollAttachment {
    let reads = Arc::clone(reads);
    let started = tokio::time::Instant::now();
    Arc::new(move |attachment| {
        let number = {
            let mut reads = reads.lock().expect("the reads lock");
            reads.push((attachment.idle_reads(), started.elapsed()));
            reads.len() - 1
        };
        on_read(number);
        Box::pin(async move {
            Ok(if number == answer_at {
                Waiting::Answered(finished(Vec::new()))
            } else {
                Waiting::Poll { after }
            })
        })
    })
}

fn recorded(reads: &Reads) -> Vec<(u32, Duration)> {
    reads.lock().expect("the reads lock").clone()
}

async fn converse_plainly(calls: &CallUseCases, call_id: CallId) -> Vec<Event> {
    let (mut link, events) = Link::new();
    converse_with(
        calls,
        &Drain::new(),
        &mut link,
        call_id,
        (BranchFrames::Declined, ProgressFrames::Declined),
    )
    .await;
    events.lock().unwrap().clone()
}

const SECOND: Duration = Duration::from_secs(1);

#[tokio::test(start_paused = true)]
async fn each_read_that_finds_the_call_idle_while_its_notifications_are_delivered_counts_one_more()
{
    let call_id = CallId::generate();
    let notices = Notices::new();
    let reads = Reads::default();
    let mut calls = unused_calls();
    calls.watch = notices.watch();
    calls.poll = idling(SECOND, 5, &reads, |_| {});

    let events = converse_plainly(&calls, call_id).await;

    assert_eq!(events, vec![Event::Finished(ok())]);
    assert_eq!(
        recorded(&reads)
            .iter()
            .map(|(idle, _)| *idle)
            .collect::<Vec<_>>(),
        [0, 0, 1, 2, 3, 4],
        "the read that opens the watch is no idle read"
    );
}

/// A watch opened on `backend` as a node opens it, on a node clock that stands still.
fn opened_on(backend: crate::test_backend::FakeBackend) -> crate::call_use_cases::WatchCall {
    let backend = Arc::new(backend);
    let clock = crate::test_support::local_clock();
    Arc::new(move |call_id| {
        let (backend, clock) = (Arc::clone(&backend), Arc::clone(&clock));
        Box::pin(async move { CallWatch::open(backend.as_ref(), &*clock, call_id).await })
    })
}

#[tokio::test(start_paused = true)]
async fn on_a_backend_that_publishes_notifications_the_idle_reads_count_one_more_each_time_through_the_real_watch()
 {
    let backend = crate::test_backend::FakeBackend::new(crate::test_support::backend_clock());
    backend.notifying();
    let reads = Reads::default();
    let mut calls = unused_calls();
    calls.watch = opened_on(backend);
    calls.poll = idling(SECOND, 5, &reads, |_| {});

    let events = converse_plainly(&calls, CallId::generate()).await;

    assert_eq!(events, vec![Event::Finished(ok())]);
    assert_eq!(
        recorded(&reads)
            .iter()
            .map(|(idle, _)| *idle)
            .collect::<Vec<_>>(),
        [0, 0, 1, 2, 3, 4]
    );
}

/// The wait each read is answered with, in the order of the reads: sentinels no formula of the conversation
/// produces, so that a read made at the sum of them waited exactly what the poll said and nothing else.
const SAID: [Duration; 6] = [
    Duration::from_secs(3),
    Duration::from_secs(5),
    Duration::from_secs(7),
    Duration::from_secs(11),
    Duration::from_secs(13),
    Duration::from_secs(17),
];

/// A poll that records each read (how many idle reads it was told of, and when on the paused clock), answers the
/// read numbered `answer_at` (from zero) with the result and every other read with the wait `SAID` holds for
/// its number.
fn saying(answer_at: usize, reads: &Reads) -> crate::call_use_cases::PollAttachment {
    let reads = Arc::clone(reads);
    let started = tokio::time::Instant::now();
    Arc::new(move |attachment| {
        let number = {
            let mut reads = reads.lock().expect("the reads lock");
            reads.push((attachment.idle_reads(), started.elapsed()));
            reads.len() - 1
        };
        Box::pin(async move {
            Ok(if number == answer_at {
                Waiting::Answered(finished(Vec::new()))
            } else {
                Waiting::Poll {
                    after: SAID[number],
                }
            })
        })
    })
}

async fn converse_plainly_without_keepalive(calls: &CallUseCases) -> Vec<Event> {
    let (mut link, events) = Link::new();
    converse_every(
        LONG,
        calls,
        &Drain::new(),
        &mut link,
        CallId::generate(),
        (BranchFrames::Declined, ProgressFrames::Declined),
    )
    .await;
    events.lock().unwrap().clone()
}

#[tokio::test(start_paused = true)]
async fn on_a_backend_that_publishes_nothing_no_read_is_told_of_idle_reads_and_each_wait_is_the_one_the_poll_said()
 {
    let backend = crate::test_backend::FakeBackend::new(crate::test_support::backend_clock());
    let reads = Reads::default();
    let mut calls = unused_calls();
    calls.watch = opened_on(backend);
    calls.poll = saying(5, &reads);

    let events = converse_plainly_without_keepalive(&calls).await;

    assert_eq!(events, vec![Event::Finished(ok())]);
    assert_eq!(
        recorded(&reads),
        [
            (0, Duration::ZERO),
            (0, Duration::ZERO),
            (0, SAID[1]),
            (0, SAID[1] + SAID[2]),
            (0, SAID[1] + SAID[2] + SAID[3]),
            (0, SAID[1] + SAID[2] + SAID[3] + SAID[4]),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn on_a_backend_that_publishes_each_read_is_told_one_more_idle_read_and_waits_the_time_the_poll_said()
 {
    let backend = crate::test_backend::FakeBackend::new(crate::test_support::backend_clock());
    backend.notifying();
    let reads = Reads::default();
    let mut calls = unused_calls();
    calls.watch = opened_on(backend);
    calls.poll = saying(5, &reads);

    let events = converse_plainly_without_keepalive(&calls).await;

    assert_eq!(events, vec![Event::Finished(ok())]);
    assert_eq!(
        recorded(&reads),
        [
            (0, Duration::ZERO),
            (0, Duration::ZERO),
            (1, SAID[1]),
            (2, SAID[1] + SAID[2]),
            (3, SAID[1] + SAID[2] + SAID[3]),
            (4, SAID[1] + SAID[2] + SAID[3] + SAID[4]),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_change_of_the_call_reads_it_at_once_and_counts_idle_reads_from_none_again() {
    let call_id = CallId::generate();
    let notices = Notices::new();
    let reads = Reads::default();
    let mut calls = unused_calls();
    calls.watch = notices.watch();
    let wake = notices.clone();
    calls.poll = idling(SECOND, 6, &reads, move |number| {
        if number == 3 {
            wake.send(the_call_changed(call_id));
        }
    });

    converse_plainly(&calls, call_id).await;

    let reads = recorded(&reads);
    assert_eq!(
        reads.iter().map(|(idle, _)| *idle).collect::<Vec<_>>(),
        [0, 0, 1, 2, 0, 1, 2]
    );
    assert_eq!(
        reads[4].1, reads[3].1,
        "the read the change asks for is made at once"
    );
}

#[tokio::test(start_paused = true)]
async fn a_resumed_delivery_reads_the_call_at_once_and_counts_idle_reads_from_none_again() {
    use ostrel_backend::types::{Delivery, Event as Notice};
    let call_id = CallId::generate();
    let notices = Notices::new();
    let reads = Reads::default();
    let mut calls = unused_calls();
    calls.watch = notices.watch();
    let wake = notices.clone();
    calls.poll = idling(SECOND, 6, &reads, move |number| {
        if number == 3 {
            wake.send(Notice::Delivery(Delivery::Resumed));
        }
    });

    converse_plainly(&calls, call_id).await;

    let reads = recorded(&reads);
    assert_eq!(
        reads.iter().map(|(idle, _)| *idle).collect::<Vec<_>>(),
        [0, 0, 1, 2, 0, 1, 2]
    );
    assert_eq!(
        reads[4].1, reads[3].1,
        "a delivery that came back may have missed a change, so the call is read at once"
    );
}

#[tokio::test(start_paused = true)]
async fn while_delivery_is_interrupted_every_read_is_told_of_no_idle_read_and_each_notice_reads_at_once()
 {
    use ostrel_backend::types::{Delivery, Event as Notice};
    let call_id = CallId::generate();
    let notices = Notices::new();
    let reads = Reads::default();
    let mut calls = unused_calls();
    calls.watch = notices.watch();
    let lapse = notices.clone();
    calls.poll = idling(SECOND, 5, &reads, move |number| {
        if number == 1 {
            lapse.send(Notice::Delivery(Delivery::Interrupted));
        }
    });

    converse_plainly(&calls, call_id).await;

    let reads = recorded(&reads);
    assert_eq!(
        reads.iter().map(|(idle, _)| *idle).collect::<Vec<_>>(),
        [0, 0, 0, 0, 0, 0],
        "the poll of an interrupted delivery is the poll interval alone"
    );
    assert_eq!(reads[2].1, reads[1].1, "the interruption is read at once");
    assert_eq!(
        reads[3].1.checked_sub(reads[2].1).unwrap(),
        SECOND,
        "the reads that follow are a poll interval apart"
    );
}

#[tokio::test(start_paused = true)]
async fn a_party_whose_call_has_no_subscription_is_told_of_no_idle_read() {
    let call_id = CallId::generate();
    let reads = Reads::default();
    let mut calls = unused_calls();
    calls.poll = idling(SECOND, 4, &reads, |_| {});

    converse_plainly(&calls, call_id).await;

    assert_eq!(
        recorded(&reads)
            .iter()
            .map(|(idle, _)| *idle)
            .collect::<Vec<_>>(),
        [0, 0, 0, 0, 0]
    );
}

#[tokio::test(start_paused = true)]
async fn the_keepalive_reads_the_call_and_does_not_start_the_idle_reads_over() {
    let call_id = CallId::generate();
    let notices = Notices::new();
    let reads = Reads::default();
    let mut calls = unused_calls();
    calls.watch = notices.watch();
    calls.poll = idling(LONG, 3, &reads, |_| {});

    converse_plainly(&calls, call_id).await;

    let reads = recorded(&reads);
    assert_eq!(
        reads.iter().map(|(idle, _)| *idle).collect::<Vec<_>>(),
        [0, 0, 1, 2]
    );
    assert_eq!(reads[2].1, KEEPALIVE);
    assert_eq!(reads[3].1, KEEPALIVE * 2);
}

fn idle_counts(reads: &Reads) -> Vec<u32> {
    recorded(reads).iter().map(|(idle, _)| *idle).collect()
}

#[tokio::test(start_paused = true)]
async fn a_read_that_sent_the_party_a_branch_is_no_idle_read() {
    let call_id = CallId::generate();
    let notices = Notices::new();
    let reads = Reads::default();
    let mut calls = unused_calls();
    calls.watch = notices.watch();
    let seen = Arc::clone(&reads);
    calls.poll_branches = Arc::new(move |attachment, _given| {
        let number = {
            let mut seen = seen.lock().expect("the reads lock");
            seen.push((attachment.idle_reads(), Duration::ZERO));
            seen.len() - 1
        };
        Box::pin(async move {
            Ok(Polled {
                branches: if number == 3 {
                    vec![branch("east")]
                } else {
                    Vec::new()
                },
                waiting: if number == 6 {
                    Waiting::Answered(finished(Vec::new()))
                } else {
                    Waiting::Poll { after: SECOND }
                },
                progress: None,
            })
        })
    });
    let (mut link, events) = Link::new();

    converse_with(
        &calls,
        &Drain::new(),
        &mut link,
        call_id,
        (BranchFrames::Wanted, ProgressFrames::Declined),
    )
    .await;

    assert_eq!(
        *events.lock().unwrap(),
        vec![Event::Branch("east".to_owned()), Event::Finished(ok())]
    );
    assert_eq!(
        idle_counts(&reads),
        [0, 0, 1, 2, 0, 1, 2],
        "the read that found a branch found news, which a lost wake would have left to the poll"
    );
}

#[tokio::test(start_paused = true)]
async fn a_report_sent_to_the_party_is_news_and_a_report_read_again_is_not() {
    let call_id = CallId::generate();
    let notices = Notices::new();
    let reads = Reads::default();
    let mut calls = unused_calls();
    calls.watch = notices.watch();
    let seen = Arc::clone(&reads);
    calls.poll_progress = Arc::new(move |attachment| {
        let number = {
            let mut seen = seen.lock().expect("the reads lock");
            seen.push((attachment.idle_reads(), Duration::ZERO));
            seen.len() - 1
        };
        Box::pin(async move {
            Ok(Polled {
                branches: Vec::new(),
                waiting: if number == 5 {
                    Waiting::Answered(finished(Vec::new()))
                } else {
                    Waiting::Poll { after: SECOND }
                },
                progress: (number >= 2).then(|| read_at(report(40), 0)),
            })
        })
    });
    let (mut link, events) = Link::new();

    converse_with(
        &calls,
        &Drain::new(),
        &mut link,
        call_id,
        (BranchFrames::Declined, ProgressFrames::Wanted),
    )
    .await;

    assert_eq!(
        *events.lock().unwrap(),
        vec![Event::Progress(report(40)), Event::Finished(ok())]
    );
    assert_eq!(
        idle_counts(&reads),
        [0, 0, 1, 0, 1, 2],
        "the read that sent the report found news; the same report read again found nothing"
    );
}

#[tokio::test(start_paused = true)]
async fn the_watch_opening_starts_the_idle_reads_over() {
    let call_id = CallId::generate();
    let notices = Notices::new();
    let reads = Reads::default();
    let (open, opens) = tokio::sync::oneshot::channel::<()>();
    let opens = Arc::new(Mutex::new(Some(opens)));
    let opened = notices.watch();
    let mut calls = unused_calls();
    calls.watch = Arc::new(move |call_id| {
        let opens = opens.lock().expect("the opening lock").take();
        let opened = Arc::clone(&opened);
        Box::pin(async move {
            if let Some(opens) = opens {
                let _released = opens.await;
            }
            opened(call_id).await
        })
    });
    let open = Mutex::new(Some(open));
    calls.poll = idling(SECOND, 6, &reads, move |number| {
        if number == 3
            && let Some(open) = open.lock().expect("the open lock").take()
        {
            open.send(()).expect("the watch waits to open");
        }
    });

    converse_plainly(&calls, call_id).await;

    assert_eq!(
        idle_counts(&reads),
        [0, 0, 0, 0, 0, 1, 2],
        "reads made before the watch opened count for nothing once it is open"
    );
}

#[tokio::test(start_paused = true)]
async fn a_cancel_of_the_party_starts_the_idle_reads_over() {
    let call_id = CallId::generate();
    let notices = Notices::new();
    let reads = Reads::default();
    let (ask, asked) = tokio::sync::mpsc::unbounded_channel();
    let mut calls = unused_calls();
    calls.watch = notices.watch();
    calls.cancel = Arc::new(|_, _, _, _, _| Box::pin(async { Ok(CancelResult::NotFound) }));
    calls.poll = idling(SECOND, 6, &reads, move |number| {
        if number == 3 {
            ask.send(Asked::Cancel(
                CancelReason::try_from("changed my mind".to_owned()).expect("a reason"),
            ))
            .expect("the conversation listens");
        }
    });
    let (mut link, _events) = Link::new();
    link.asked_later = Some(asked);

    converse_with(
        &calls,
        &Drain::new(),
        &mut link,
        call_id,
        (BranchFrames::Declined, ProgressFrames::Declined),
    )
    .await;

    assert_eq!(idle_counts(&reads), [0, 0, 1, 2, 0, 1, 2]);
}

#[tokio::test(start_paused = true)]
async fn a_delivery_that_was_interrupted_and_resumed_reads_the_call_each_time_and_starts_the_idle_reads_over()
 {
    use ostrel_backend::types::{Delivery, Event as Notice};
    let call_id = CallId::generate();
    let notices = Notices::new();
    let reads = Reads::default();
    let mut calls = unused_calls();
    calls.watch = notices.watch();
    let lapse = notices.clone();
    calls.poll = idling(SECOND, 6, &reads, move |number| match number {
        2 => lapse.send(Notice::Delivery(Delivery::Interrupted)),
        3 => lapse.send(Notice::Delivery(Delivery::Resumed)),
        _ => {}
    });

    converse_plainly(&calls, call_id).await;

    let reads = recorded(&reads);
    assert_eq!(
        reads.iter().map(|(idle, _)| *idle).collect::<Vec<_>>(),
        [0, 0, 1, 0, 0, 1, 2],
        "the interrupted read is told of none, and the resumed one counts from none again"
    );
    assert_eq!(reads[3].1, reads[2].1, "the interruption is read at once");
    assert_eq!(reads[4].1, reads[3].1, "the resumption is read at once");
}
