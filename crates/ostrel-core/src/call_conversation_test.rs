use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ostrel_config::ListenerKind;
use ostrel_proto::identifiers::{CallId, Ts};
use ostrel_proto::ostrel::gateway::v1::{
    BranchResult, Executed, Outcome, OutcomeCode, Progress, RejectReason,
};

use super::*;
use crate::attachments::CallRefused;
use crate::cancellation::CancelResult;
use crate::drain::Drain;
use crate::test_support::calling_client;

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
            None => std::future::pending().await,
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

/// Every use case answers that it is not used, except the ones a test programs.
fn unused_calls() -> CallUseCases {
    CallUseCases {
        admit: Arc::new(|_| unreachable!("the conversation admits nothing")),
        attach: Arc::new(|_, _, _, _, _| unreachable!("the conversation attaches nothing")),
        watch: Arc::new(|call_id| Box::pin(async move { CallWatch::unwatched(call_id) })),
        poll: Arc::new(|_| unreachable!("the poll is programmed")),
        poll_branches: Arc::new(|_, _| unreachable!("the poll with branches is programmed")),
        poll_progress: Arc::new(|_| unreachable!("the poll with progress is programmed")),
        look_up: Arc::new(|_, _, _| unreachable!("the conversation looks nothing up")),
        look_up_after_cancel: Arc::new(|_, _, _| unreachable!("no lookup after a cancel")),
        cancel: Arc::new(|_, _, _, _, _| unreachable!("the cancel is programmed")),
        cancel_unruled: Arc::new(|_, _, _| unreachable!("the unruled cancel is programmed")),
        cancel_on: Arc::new(|_, _, _, _| unreachable!("the conversation cancels on no listener")),
        cancel_by_key: Arc::new(|_, _, _, _, _| unreachable!("the conversation cancels no key")),
        append_item: Arc::new(|_, _, _| unreachable!("the conversation appends nothing")),
        append_end: Arc::new(|_, _| unreachable!("the conversation appends nothing")),
        grant_credits: Arc::new(|_, _, _| unreachable!("the conversation grants nothing")),
        read_stream: Arc::new(|_| unreachable!("the conversation reads no stream")),
        tell_credits: Arc::new(|_| unreachable!("the conversation tells no credits")),
        interrupt_stream: Arc::new(|_, _| unreachable!("the conversation interrupts no stream")),
        end_stream_violating: Arc::new(|_, _| unreachable!("the conversation ends no stream")),
        count_stream_item: Arc::new(|_, _| unreachable!("the conversation counts no item")),
    }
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
            departure: Departure::Cancels,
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

/// A streaming caller that leaves, whose conversation takes a departure as `departure` says, and the cancels asked
/// of the node meanwhile.
async fn streaming_caller_leaves(
    departure: Departure,
    draining: bool,
) -> (CallId, Vec<(CallId, String, String)>) {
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
            departure,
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
async fn a_streaming_caller_that_leaves_a_draining_node_that_does_not_take_it_for_a_departure_leaves_its_call_running()
 {
    let (_call_id, cancelled) =
        streaming_caller_leaves(Departure::CancelsUnlessDraining, true).await;

    assert_eq!(cancelled, Vec::new());
}

#[tokio::test(start_paused = true)]
async fn a_streaming_caller_that_leaves_a_node_that_is_not_draining_has_its_call_cancelled_whatever_the_departure_rule()
 {
    let (call_id, cancelled) =
        streaming_caller_leaves(Departure::CancelsUnlessDraining, false).await;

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
async fn a_streaming_caller_that_leaves_a_draining_node_whose_departure_always_cancels_has_its_call_cancelled()
 {
    let (call_id, cancelled) = streaming_caller_leaves(Departure::Cancels, true).await;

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

async fn departed_caller_cancelled(departure: Departure, draining: bool) -> Vec<String> {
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
            departure,
            surface: ListenerKind::Grpc,
        },
        &calling_client(),
        call_id,
    )
    .await;
    cancelled.lock().unwrap().clone()
}

#[tokio::test(start_paused = true)]
async fn a_departed_caller_found_while_the_node_drains_has_nothing_cancelled_unless_the_rule_always_cancels()
 {
    assert_eq!(
        departed_caller_cancelled(Departure::CancelsUnlessDraining, true).await,
        Vec::<String>::new()
    );
    assert_eq!(
        departed_caller_cancelled(Departure::Cancels, true).await,
        vec!["CALLER_DETACHED".to_owned()]
    );
}

#[tokio::test(start_paused = true)]
async fn a_departed_caller_found_while_the_node_does_not_drain_has_its_call_cancelled_as_detached()
{
    assert_eq!(
        departed_caller_cancelled(Departure::CancelsUnlessDraining, false).await,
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
    assert_eq!(reads.lock().unwrap().len(), 3);
    assert_eq!(
        started.elapsed(),
        Duration::from_secs(2),
        "the change between the first read and the open watch is read when the watch opens"
    );
}

/// A poll that records, for each read, whether the attachment it was given says a subscribed watch serves it.
fn polling_and_noting_the_watch(
    answers: Vec<Waiting>,
    served: &Arc<Mutex<Vec<bool>>>,
) -> crate::call_use_cases::PollAttachment {
    let answered = polling(answers);
    let served = Arc::clone(served);
    Arc::new(move |attachment| {
        served
            .lock()
            .expect("the reads lock")
            .push(attachment.is_served_by_a_watch());
        answered(attachment)
    })
}

#[tokio::test(start_paused = true)]
async fn the_reads_of_a_party_say_whether_a_subscribed_watch_serves_it() {
    let call_id = CallId::generate();
    let served = Arc::new(Mutex::new(Vec::new()));
    let mut calls = unused_calls();
    calls.poll = polling_and_noting_the_watch(
        vec![
            Waiting::Poll { after: LONG },
            Waiting::Poll { after: LONG },
            Waiting::Answered(finished(Vec::new())),
        ],
        &served,
    );
    calls.watch = watching(vec![the_call_changed(call_id)]);
    let (mut link, _events) = Link::new();

    converse_every(
        LONG * 2,
        &calls,
        &Drain::new(),
        &mut link,
        call_id,
        (BranchFrames::Declined, ProgressFrames::Declined),
    )
    .await;

    assert_eq!(
        *served.lock().unwrap(),
        vec![true, true, true],
        "a watch that holds a subscription serves every read"
    );
}

#[tokio::test(start_paused = true)]
async fn the_reads_of_a_party_whose_watch_never_subscribed_say_it_is_not_served() {
    let call_id = CallId::generate();
    let served = Arc::new(Mutex::new(Vec::new()));
    let mut calls = unused_calls();
    calls.poll = polling_and_noting_the_watch(
        vec![
            Waiting::Poll { after: Duration::from_secs(1) },
            Waiting::Poll { after: Duration::from_secs(1) },
            Waiting::Answered(finished(Vec::new())),
        ],
        &served,
    );
    let (mut link, _events) = Link::new();

    converse_every(
        LONG * 2,
        &calls,
        &Drain::new(),
        &mut link,
        call_id,
        (BranchFrames::Declined, ProgressFrames::Declined),
    )
    .await;

    assert_eq!(*served.lock().unwrap(), vec![false, false, false]);
}
