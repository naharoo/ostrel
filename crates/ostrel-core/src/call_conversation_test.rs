use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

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
    Progress,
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

    fn progress(&mut self, _report: Progress) -> impl Future<Output = Open> + Send {
        std::future::ready(self.record(Event::Progress))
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

    fn forward_stream(&mut self, _cause: Cause) -> impl Future<Output = Open> + Send {
        std::future::ready(Open::Yes)
    }

    fn stream_polls(&self) -> bool {
        false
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
        cancel: Arc::new(|_, _, _, _| unreachable!("the cancel is programmed")),
        cancel_unruled: Arc::new(|_, _, _| unreachable!("the unruled cancel is programmed")),
        cancel_on: Arc::new(|_, _, _, _| unreachable!("the conversation cancels on no listener")),
        cancel_by_key: Arc::new(|_, _, _, _, _| unreachable!("the conversation cancels no key")),
        append_item: Arc::new(|_, _, _| unreachable!("the conversation appends nothing")),
        append_end: Arc::new(|_, _| unreachable!("the conversation appends nothing")),
        grant_credits: Arc::new(|_, _, _| unreachable!("the conversation grants nothing")),
        read_stream: Arc::new(|_| unreachable!("the conversation reads no stream")),
        tell_credits: Arc::new(|_| unreachable!("the conversation tells no credits")),
        interrupt_stream: Arc::new(|_| unreachable!("the conversation interrupts no stream")),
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
    let waits = Waits::on_runtime();
    converse_until_settled(
        Seams {
            calls,
            waits: &waits,
            drain: &drain.signal(),
            keepalive_interval: KEEPALIVE,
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
    calls.cancel = Arc::new(move |party, id, reason, role| {
        seen.lock().expect("the cancels lock").push((
            party.client.id,
            id,
            reason.into_string(),
            role,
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
            CallRole::MadeTheCall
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
