//! What a test of the call answers is built from: waits the test fires itself, use cases that fail where a
//! test did not program them, and a router that answers through [`HttpCalls`].

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Response};
use ostrel_core::attachments::{
    Attached, CallLookup, CallRefused, CallState, CallWatch, CancelAnswer, Finished, InProgress,
    Polled, Waiting,
};
use ostrel_core::call_log::LogTrace;
use ostrel_core::call_revision::{CallTelling, RevisionUnread};
use ostrel_core::call_use_cases::{
    AttachToCall, CallUseCases, CancelUnruled, LookUpAfterCancel, LookUpCall,
    PollAttachmentWithBranches,
};
use ostrel_core::drain::Drain;
use ostrel_core::waits::Wait;
use ostrel_gateway_proto::identifiers::Ts;
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};
use tokio::sync::{Notify, oneshot};

use crate::http_calls::{HttpCalls, HttpCallsSettings, HttpWaits, ReadTelling, TellingOf};
use crate::test_support::{Node, access_token, listener, request, send};

/// The answer of a request started on a task of its own, or a failure where none comes.
pub(crate) async fn answer_of(sent: tokio::task::JoinHandle<Response<Body>>) -> Response<Body> {
    tokio::time::timeout(FAILURE_BOUND, sent)
        .await
        .expect("the request is answered")
        .expect("the request task ends")
}

/// The longest a synchronous request waits, distinct from every other duration of a test.
pub(crate) const MAX_SYNC_WAIT: Duration = Duration::from_secs(7);
/// How often a read of a call resource looks again when nothing woke it.
pub(crate) const POLL_INTERVAL: Duration = Duration::from_secs(3);
/// How long a test waits for a condition before it reports the one it last saw.
pub(crate) const FAILURE_BOUND: Duration = Duration::from_secs(30);
/// How often an event stream says it is alive.
pub(crate) const SSE_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(11);

struct Sleeper {
    after: Duration,
    wake: Option<oneshot::Sender<()>>,
}

/// Counts the sleeps that were dropped before they ended, which is how a test sees that what slept was ended.
struct DroppedMark {
    dropped: Arc<AtomicUsize>,
    announce: Arc<Notify>,
    ran_out: bool,
}

impl Drop for DroppedMark {
    fn drop(&mut self) {
        if !self.ran_out {
            self.dropped.fetch_add(1, Ordering::SeqCst);
            self.announce.notify_one();
        }
    }
}

/// Waits that end when the test says so, and that say what they were asked for.
#[derive(Clone, Default)]
pub(crate) struct Gate {
    sleepers: Arc<Mutex<Vec<Sleeper>>>,
    registered: Arc<Notify>,
    dropped: Arc<AtomicUsize>,
    announce_drop: Arc<Notify>,
}

impl Gate {
    pub(crate) fn wait(&self) -> Wait {
        let gate = self.clone();
        Wait::new(move |after| {
            let (wake, woken) = oneshot::channel();
            gate.sleepers.lock().unwrap().push(Sleeper {
                after,
                wake: Some(wake),
            });
            gate.registered.notify_one();
            let mark = DroppedMark {
                dropped: Arc::clone(&gate.dropped),
                announce: Arc::clone(&gate.announce_drop),
                ran_out: false,
            };
            Box::pin(async move {
                let mut mark = mark;
                drop(woken.await);
                mark.ran_out = true;
            })
        })
    }

    /// Resolves once `count` sleeps were asked for.
    pub(crate) async fn asked(&self, count: usize) {
        let asked = async {
            loop {
                let registered = self.registered.notified();
                if self.sleepers.lock().unwrap().len() >= count {
                    return;
                }
                registered.await;
            }
        };
        tokio::time::timeout(FAILURE_BOUND, asked)
            .await
            .unwrap_or_else(|_elapsed| {
                panic!(
                    "{count} sleeps were never asked for, only {:?}",
                    self.durations()
                )
            });
    }

    /// Resolves once `count` sleeps were dropped: what slept was ended without the sleep running out.
    pub(crate) async fn dropped(&self, count: usize) {
        let dropped = async {
            loop {
                let announced = self.announce_drop.notified();
                if self.dropped.load(Ordering::SeqCst) >= count {
                    return;
                }
                announced.await;
            }
        };
        tokio::time::timeout(FAILURE_BOUND, dropped)
            .await
            .unwrap_or_else(|_elapsed| {
                panic!(
                    "{count} sleeps were never dropped, only {}",
                    self.dropped.load(Ordering::SeqCst)
                )
            });
    }

    /// What each sleep asked for, in the order they were asked.
    pub(crate) fn durations(&self) -> Vec<Duration> {
        self.sleepers
            .lock()
            .unwrap()
            .iter()
            .map(|sleeper| sleeper.after)
            .collect()
    }

    /// Ends the `index`th sleep that was asked for.
    pub(crate) fn end(&self, index: usize) {
        let wake = self.sleepers.lock().unwrap()[index]
            .wake
            .take()
            .expect("the sleep is ended once");
        wake.send(()).expect("the sleep is still awaited");
    }
}

/// Every use case fails where the test did not program it.
pub(crate) fn unused_calls() -> CallUseCases {
    CallUseCases {
        admit: Arc::new(|_| unreachable!("the call answers admit nothing")),
        attach: Arc::new(|_, _, _, _, _| unreachable!("no attach")),
        watch: Arc::new(|call_id| Box::pin(async move { CallWatch::unwatched(call_id) })),
        poll: Arc::new(|_| unreachable!("the poll is programmed")),
        poll_branches: Arc::new(|_, _| unreachable!("no poll with branches")),
        poll_progress: Arc::new(|_| unreachable!("no poll with progress")),
        look_up: Arc::new(|_, _, _| unreachable!("the look up is programmed")),
        look_up_after_cancel: Arc::new(|_, _, _| {
            unreachable!("the look up after a cancel is programmed")
        }),
        cancel: Arc::new(|_, _, _, _, _| unreachable!("no stream cancel")),
        cancel_unruled: Arc::new(|_, _, _| unreachable!("no unruled cancel")),
        cancel_on: Arc::new(|_, _, _, _| unreachable!("the cancel is programmed")),
        cancel_by_key: Arc::new(|_, _, _, _, _| unreachable!("the cancel by key is programmed")),
        append_item: Arc::new(|_, _, _| unreachable!("no items")),
        append_end: Arc::new(|_, _| unreachable!("no items")),
        grant_credits: Arc::new(|_, _, _| unreachable!("no credits")),
        read_stream: Arc::new(|_| unreachable!("no stream")),
        tell_credits: Arc::new(|_| unreachable!("no stream")),
        interrupt_stream: Arc::new(|_, _| unreachable!("no stream")),
        end_stream_violating: Arc::new(|_, _| unreachable!("no stream")),
        count_stream_item: Arc::new(|_, _| unreachable!("no stream")),
    }
}

/// A poll that answers each read in turn and the last answer again after that.
pub(crate) fn polling(
    answers: Vec<Result<Waiting, CallRefused>>,
    log: &Log,
) -> ostrel_core::call_use_cases::PollAttachment {
    let answers = Arc::new(Mutex::new(VecDeque::from(answers)));
    let log = log.clone();
    Arc::new(move |attachment| {
        let answers = Arc::clone(&answers);
        let log = log.clone();
        Box::pin(async move {
            log.add(&format!("poll {}", attachment.call_id()));
            let mut answers = answers.lock().unwrap();
            let next = if answers.len() > 1 || matches!(answers.front(), Some(Err(_))) {
                answers.pop_front()
            } else {
                answers.front().map(|only| match only {
                    Ok(Waiting::Poll { after }) => Ok(Waiting::Poll { after: *after }),
                    Ok(Waiting::Answered(finished)) => Ok(Waiting::Answered(finished.clone())),
                    Err(_) => unreachable!("a refusal is answered once"),
                })
            };
            next.expect("an answer is programmed")
        })
    })
}

/// What the use cases of a test were asked, in order.
#[derive(Clone, Default)]
pub(crate) struct Log(Arc<Mutex<Vec<String>>>);

impl Log {
    pub(crate) fn add(&self, entry: &str) {
        self.0.lock().unwrap().push(entry.to_owned());
    }

    pub(crate) fn entries(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
}

/// A telling of a revision that is not deprecated: a result is `{"told": <bytes>}`, a declared error is
/// `{"error": <type>}`.
pub(crate) fn telling(deprecated: bool) -> CallTelling {
    CallTelling::new(
        deprecated,
        |payload| Ok(format!("{{\"told\":{}}}", payload.len()).into_bytes()),
        |error| Ok(format!("{{\"error\":\"{}\"}}", error.r#type).into_bytes()),
    )
}

/// A read of the revision of a call that answers `telling` whatever it is asked.
pub(crate) fn reading(telling: CallTelling) -> ReadTelling {
    Arc::new(move |_| {
        let telling = telling.clone();
        Box::pin(async move { Ok(telling) })
    })
}

/// A read of a revision that the node cannot read.
pub(crate) fn unreadable() -> ReadTelling {
    Arc::new(|_| {
        Box::pin(async {
            Err(RevisionUnread::Unreadable {
                op: "acme.orders.v1.Orders/Create".parse().expect("an op id"),
                revision: 3,
            })
        })
    })
}

pub(crate) fn finished(code: OutcomeCode, response: &'static [u8]) -> Finished {
    Finished {
        outcome: Outcome {
            code: code.into(),
            executed: Executed::Yes.into(),
            attempts: 1,
            ..Outcome::default()
        },
        response: response.into(),
        branches: Vec::new(),
    }
}

pub(crate) fn lookup_of(finished: Finished) -> CallLookup {
    CallLookup::Finished {
        op: "acme.orders.v1.Orders/Create".parse().expect("an op id"),
        finished,
        cancel_requested: false,
    }
}

/// An edge whose accepted calls and call resources are answered by [`HttpCalls`].
pub(crate) struct Rig {
    pub(crate) router: Router,
    pub(crate) poll: Gate,
    pub(crate) hold: Gate,
    pub(crate) keepalive: Gate,
    pub(crate) drain: Drain,
}

pub(crate) fn rig(node: &Node, calls: CallUseCases, telling: ReadTelling) -> Rig {
    let poll = Gate::default();
    let hold = Gate::default();
    let keepalive = Gate::default();
    let drain = Drain::new();
    let answers = HttpCalls::new(
        calls,
        listener(true),
        telling,
        HttpWaits {
            poll: poll.wait(),
            hold: hold.wait(),
            keepalive: keepalive.wait(),
            call_watch: None,
        },
        HttpCallsSettings {
            max_sync_wait: MAX_SYNC_WAIT,
            poll_interval: POLL_INTERVAL,
            sse_keepalive_interval: SSE_KEEPALIVE_INTERVAL,
            logged_user_attributes: Vec::new(),
        },
        drain.signal(),
    );
    let router = node.router_answering(Arc::new(answers), true, false);
    Rig {
        router,
        poll,
        hold,
        keepalive,
        drain,
    }
}

impl Rig {
    pub(crate) async fn call(
        &self,
        method: Method,
        path: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Response<Body> {
        let token = format!("Bearer {}", access_token().await);
        let mut all = vec![("authorization", token.as_str())];
        all.extend_from_slice(headers);
        send(&self.router, request(method, path, &all, body)).await
    }

    /// Sends the request on a task of its own, so that the test can drive what it waits for.
    pub(crate) async fn start(
        &self,
        method: Method,
        path: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> tokio::task::JoinHandle<Response<Body>> {
        let token = format!("Bearer {}", access_token().await);
        let mut all = vec![("authorization".to_owned(), token)];
        all.extend(
            headers
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned())),
        );
        let router = self.router.clone();
        let path = path.to_owned();
        let body = body.to_vec();
        tokio::spawn(async move {
            let all: Vec<(&str, &str)> = all
                .iter()
                .map(|(name, value)| (name.as_str(), value.as_str()))
                .collect();
            send(&router, request(method, &path, &all, &body)).await
        })
    }
}

/// A read of the revision of a call that logs what it was asked for.
pub(crate) fn reading_logged(telling: CallTelling, log: &Log) -> ReadTelling {
    let log = log.clone();
    Arc::new(move |of: TellingOf| {
        match &of {
            TellingOf::Call(call_id) => log.add(&format!("telling call {call_id}")),
            TellingOf::Op { op, revision } => log.add(&format!("telling op {op} {revision}")),
        }
        let telling = telling.clone();
        Box::pin(async move { Ok(telling) })
    })
}

/// A call that has not finished, in `state`.
pub(crate) fn running(state: CallState) -> CallLookup {
    CallLookup::InProgress {
        op: "acme.orders.v1.Orders/Create".parse().expect("an op id"),
        progress: InProgress {
            state,
            deadline: Ts::try_from(1_800_000_030_000_000).expect("an instant"),
            timeout: Duration::from_secs(30),
            cancel_requested: false,
            progress: None,
            pending_outcome: None,
            pending_branches: Vec::new(),
            attempts: 1,
        },
    }
}

/// What each look up of a call answers in turn, and the last answer again after that. It logs the caller, the
/// call and the listener it was asked for.
pub(crate) fn looking_up(answers: Vec<Result<CallLookup, CallRefused>>, log: &Log) -> LookUpCall {
    let answers = Arc::new(Mutex::new(VecDeque::from(answers)));
    let log = log.clone();
    Arc::new(move |party, call_id, listener| {
        log.add(&format!(
            "look up {} {call_id} {}",
            party.client.id, listener.name
        ));
        let answers = Arc::clone(&answers);
        Box::pin(async move { next_answer(&mut answers.lock().unwrap()) })
    })
}

/// What a look up after a cancel answers.
pub(crate) fn looking_up_after_cancel(
    answers: Vec<Result<CancelAnswer, CallRefused>>,
    log: &Log,
) -> LookUpAfterCancel {
    let answers = Arc::new(Mutex::new(VecDeque::from(answers)));
    let log = log.clone();
    Arc::new(move |party, call_id, listener| {
        log.add(&format!(
            "look up after cancel {} {call_id} {}",
            party.client.id, listener.name
        ));
        let answers = Arc::clone(&answers);
        Box::pin(async move { next_answer(&mut answers.lock().unwrap()) })
    })
}

fn next_answer<T: Clone, E>(answers: &mut VecDeque<Result<T, E>>) -> Result<T, E> {
    if answers.len() > 1 || matches!(answers.front(), Some(Err(_))) {
        return answers.pop_front().expect("an answer is programmed");
    }
    match answers.front().expect("an answer is programmed") {
        Ok(only) => Ok(only.clone()),
        Err(_) => unreachable!("a refusal is answered once"),
    }
}

/// What each attach answers in turn, and the last answer again after that. It logs the caller, the call and the
/// listener it was asked for.
pub(crate) fn attaching(answers: Vec<Result<Attached, CallRefused>>, log: &Log) -> AttachToCall {
    attaching_in(None, answers, log)
}

/// [`attaching`], where the record of the call kept `trace`.
pub(crate) fn attaching_in(
    trace: Option<LogTrace>,
    answers: Vec<Result<Attached, CallRefused>>,
    log: &Log,
) -> AttachToCall {
    let answers = Arc::new(Mutex::new(VecDeque::from(
        answers
            .into_iter()
            .map(|answer| answer.map(|attached| (attached, trace)))
            .collect::<Vec<_>>(),
    )));
    let log = log.clone();
    Arc::new(move |party, call_id, timeout, expected_op, listener| {
        log.add(&format!(
            "attach {} {call_id} {} {timeout:?} {expected_op:?}",
            party.client.id, listener.name
        ));
        let answers = Arc::clone(&answers);
        Box::pin(async move { next_answer(&mut answers.lock().unwrap()) })
    })
}

/// A read with branches that answers each read in turn and the last answer again after that.
pub(crate) fn polling_branches(
    answers: Vec<Result<Polled, CallRefused>>,
    log: &Log,
) -> PollAttachmentWithBranches {
    let answers = Arc::new(Mutex::new(VecDeque::from(answers)));
    let log = log.clone();
    Arc::new(move |attachment, given| {
        log.add(&format!(
            "poll branches {} given {}",
            attachment.call_id(),
            given.len()
        ));
        let answers = Arc::clone(&answers);
        Box::pin(async move { next_answer(&mut answers.lock().unwrap()) })
    })
}

/// A cancel of a call whose caller left, which logs what it was asked.
pub(crate) fn cancelling_unruled(log: &Log) -> CancelUnruled {
    let log = log.clone();
    Arc::new(move |call_id, client, reason| {
        log.add(&format!(
            "cancel unruled {call_id} {client} {}",
            reason.as_str()
        ));
        Box::pin(async move { Ok(ostrel_core::cancellation::CancelResult::NotFound) })
    })
}

impl Gate {
    /// Ends every sleep that was asked for and not yet ended.
    pub(crate) fn end_all(&self) {
        for sleeper in self.sleepers.lock().unwrap().iter_mut() {
            if let Some(wake) = sleeper.wake.take()
                && wake.send(()).is_err()
            {
                tracing::trace!("a sleep that was dropped was not ended");
            }
        }
    }
}
