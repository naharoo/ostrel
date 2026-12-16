//! The use cases of the call lifecycle and of responder Sessions, bound to `ostrel-core`.
//!
//! The listeners hold neither the Backend nor the node's configuration: each use case is a function this
//! module builds from the parts of the node, which live as long as the process.

use std::sync::Arc;
use std::time::SystemTime;

use bytes::Bytes;
use ostrel_auth::client::ClientAuth;
use ostrel_backend::Backend;
use ostrel_core::admission::AdmissionPipeline;
use ostrel_core::attachments::Attachments;
use ostrel_core::auth_failures::{AuthFailureReason, AuthFailures, AuthSurface};
use ostrel_core::call_use_cases::{
    AppendItem, CallUseCases, CountStreamItem, EndStreamViolating, InterruptStream, ItemDirection,
    ReadStream,
};
use ostrel_core::cancellation::Cancellations;
use ostrel_core::node_clock::NodeClock;
use ostrel_core::open_count::OpenCount;
use ostrel_core::payload_seal::PayloadSeal;
use ostrel_core::responders::session_token::SessionToken;
use ostrel_core::responders::{
    ResponderInstance, ResponderSessions, SessionId, Undeliverable, end_undeliverable,
};
use ostrel_core::stream_reader::ReadFailed;
use ostrel_core::stream_seal::StreamSealer;
use ostrel_core::stream_writer::WriteRefused;
use ostrel_edge_grpc::gateway::session::use_cases::{
    AskForClaim, AskForProgress, AskToRenew, BeginClaim, BeginHeartbeat, BookResult,
    DeclareInvocationStream, DeclareInvocationTypes, FinishClaim, FinishHeartbeat, NameInstance,
    RecordResult, ReopenQueueWatch, ResponderUseCases, Session,
};

/// The parts of a node the call use cases read, which live as long as the process.
#[derive(Clone)]
pub struct CallParts {
    pub admission: &'static AdmissionPipeline<'static>,
    pub attachments: &'static Attachments<'static>,
    pub cancellations: &'static Cancellations<'static>,
    pub backend: &'static dyn Backend,
    pub metrics: Arc<ostrel_core::metrics::Metrics>,
    pub seal: Arc<PayloadSeal>,
    pub clock: &'static NodeClock,
}

/// The node's count of the items appended to streams.
fn counting_items(metrics: Arc<ostrel_core::metrics::Metrics>) -> CountStreamItem {
    Arc::new(move |op, direction| {
        metrics.stream_item_appended(
            op,
            match direction {
                ItemDirection::Up => ostrel_core::attachments::BackendStreamDirection::Up,
                ItemDirection::Down => ostrel_core::attachments::BackendStreamDirection::Down,
            },
        );
    })
}

/// Ends a stream whose item broke its policy with the outcome the node decided.
fn ending_streams_that_broke_their_policy(backend: &'static dyn Backend) -> EndStreamViolating {
    Arc::new(move |call_id, outcome| {
        Box::pin(async move {
            ostrel_core::stream_end::end_stream_violating(backend, call_id, outcome)
                .await
                .map(|_ended| ())
        })
    })
}

/// Ends a stream `STREAM_INTERRUPTED`, as the node does for a stream whose Session it lost.
fn interrupting_streams(backend: &'static dyn Backend) -> InterruptStream {
    Arc::new(move |call_id| {
        Box::pin(async move {
            ostrel_core::stream_end::interrupt_stream(backend, call_id)
                .await
                .map(|_ended| ())
        })
    })
}

/// Appends the items of a stream sealed as the op says.
fn sealing_appended_items(
    backend: &'static dyn Backend,
    seal: Arc<PayloadSeal>,
    clock: &'static NodeClock,
) -> AppendItem {
    Arc::new(move |channel, seq, payload| {
        let seal = Arc::clone(&seal);
        Box::pin(async move {
            let sealer = StreamSealer::new(&seal, clock);
            channel
                .item(backend, &sealer, seq, Bytes::from(payload))
                .await
        })
    })
}

/// Reads the items of a stream opened, and ends the call of an item that cannot be opened.
fn opening_read_items(
    backend: &'static dyn Backend,
    seal: Arc<PayloadSeal>,
    clock: &'static NodeClock,
) -> ReadStream {
    Arc::new(move |mut reader| {
        let seal = Arc::clone(&seal);
        Box::pin(async move {
            let sealer = StreamSealer::new(&seal, clock);
            let read = reader.read(backend, &sealer).await;
            if let Err(ReadFailed::Unopenable(failure)) = &read {
                end_undeliverable(backend, reader.call_id(), Undeliverable::of(failure)).await;
            }
            (reader, read)
        })
    })
}

/// Binds every use case of the call lifecycle to the node's admission, attachments and cancellations.
pub fn call_use_cases(parts: CallParts) -> CallUseCases {
    let CallParts {
        admission,
        attachments,
        cancellations,
        backend,
        metrics,
        seal,
        clock,
    } = parts;
    let append_seal = Arc::clone(&seal);
    let read_seal = seal;
    CallUseCases {
        admit: Arc::new(move |request| Box::pin(admission.admit_identified(request))),
        attach: Arc::new(move |party, call_id, timeout, expected_op, listener| {
            Box::pin(async move {
                attachments
                    .attach(&party, call_id, timeout, expected_op.as_ref(), &listener)
                    .await
            })
        }),
        watch: Arc::new(move |call_id| Box::pin(async move { attachments.watch(call_id).await })),
        poll: Arc::new(move |attachment| {
            Box::pin(async move { attachments.poll(&attachment).await })
        }),
        poll_branches: Arc::new(move |attachment, given| {
            Box::pin(async move { attachments.poll_with_branches(&attachment, &given).await })
        }),
        poll_progress: Arc::new(move |attachment| {
            Box::pin(async move { attachments.poll_with_progress(&attachment).await })
        }),
        look_up: Arc::new(move |party, call_id, listener| {
            Box::pin(async move { attachments.look_up(&party, call_id, &listener).await })
        }),
        look_up_after_cancel: Arc::new(move |party, call_id, listener| {
            Box::pin(async move {
                attachments
                    .look_up_after_cancel(&party, call_id, &listener)
                    .await
            })
        }),
        cancel: Arc::new(move |party, call_id, reason, role, surface| {
            Box::pin(async move {
                cancellations
                    .cancel_from_stream(&party, call_id, &reason, role, surface)
                    .await
            })
        }),
        cancel_unruled: Arc::new(move |call_id, by, reason| {
            Box::pin(async move { cancellations.cancel_unruled(call_id, &by, &reason).await })
        }),
        cancel_on: Arc::new(move |party, call_id, reason, listener| {
            Box::pin(async move {
                cancellations
                    .cancel_on(&party, call_id, &reason, &listener)
                    .await
            })
        }),
        cancel_by_key: Arc::new(move |party, op, key, reason, listener| {
            Box::pin(async move {
                cancellations
                    .cancel_by_key(&party, &op, &key, &reason, &listener)
                    .await
            })
        }),
        append_item: sealing_appended_items(backend, append_seal, clock),
        append_end: Arc::new(move |channel, seq| {
            Box::pin(async move { channel.half_close(backend, seq).await })
        }),
        read_stream: opening_read_items(backend, read_seal, clock),
        count_stream_item: counting_items(metrics),
        end_stream_violating: ending_streams_that_broke_their_policy(backend),
        interrupt_stream: interrupting_streams(backend),
        tell_credits: Arc::new(move |mut forwarder| {
            Box::pin(async move {
                let told = forwarder.forward(backend).await;
                (forwarder, told)
            })
        }),
        grant_credits: Arc::new(move |mut grants, items, bytes| {
            Box::pin(async move {
                let granted = grants
                    .add(backend, items, bytes)
                    .await
                    .map_err(WriteRefused::from);
                (grants, granted)
            })
        }),
    }
}

/// What a Session this node opens is named after, which the port leaves to the node.
const SESSION_PREFIX: &str = "s_";

/// Names the Session a responder instance opens on this node, like every other identifier Ostrel generates.
#[expect(
    clippy::expect_used,
    reason = "a name that starts with the session prefix is never empty, which is the only text the port refuses"
)]
fn session_id() -> SessionId {
    SessionId::try_from(format!("{SESSION_PREFIX}{}", uuid::Uuid::now_v7()))
        .expect("a session id built from a prefix and a uuid is not empty")
}

/// The types of an op's messages, as the node's registry holds them.
fn declaring_types(sessions: &'static ResponderSessions<'static>) -> DeclareInvocationTypes {
    Arc::new(move |op, revision| {
        Box::pin(async move { sessions.invocation_types(&op, revision).await })
    })
}

/// The streaming part of the invocations a Session claimed, as the Backend's channels hold it.
fn declaring_streams(sessions: &'static ResponderSessions<'static>) -> DeclareInvocationStream {
    Arc::new(move |claimed| Box::pin(async move { sessions.invocation_stream(&claimed).await }))
}

/// The subscriptions a Session asks for again when a registration's queue watch is closed.
fn reopening_queue_watches(sessions: &'static ResponderSessions<'static>) -> ReopenQueueWatch {
    Arc::new(move |ticket, channels| {
        Box::pin(async move { sessions.reopen_queue_watch(ticket, &channels).await })
    })
}

/// The result a Session reports for one of its attempts, recorded in the Backend.
fn recording_results(sessions: &'static ResponderSessions<'static>) -> RecordResult {
    Arc::new(move |session_id, attempt, reported| {
        Box::pin(async move {
            sessions
                .record_result(&session_id, &attempt, reported)
                .await
        })
    })
}

/// What the Backend answered a result freed in the Session, where the answer says the attempt is over.
fn booking_results() -> BookResult {
    Arc::new(|session: &mut Session, attempt, recorded| {
        ResponderSessions::book_result(&mut session.registrations, attempt, recorded);
    })
}

/// The three steps of a claim: what it asks, the Backend's answer, and what it booked.
fn claiming(
    sessions: &'static ResponderSessions<'static>,
) -> (BeginClaim, AskForClaim, FinishClaim) {
    let begin: BeginClaim = Arc::new(move |session: &mut Session, reg_id| {
        sessions.begin_claim(&session.instance, &mut session.registrations, &reg_id)
    });
    let ask: AskForClaim = Arc::new(move |begun| {
        Box::pin(async move {
            let answered = sessions.ask_claim(&begun).await;
            (begun, answered)
        })
    });
    let finish: FinishClaim = Arc::new(|session: &mut Session, begun, answered| {
        ResponderSessions::finish_claim(&mut session.registrations, begun, answered)
    });
    (begin, ask, finish)
}

/// The steps of a heartbeat: what it asks, the Backend's two answers, and what it booked.
fn heartbeating(
    sessions: &'static ResponderSessions<'static>,
) -> (BeginHeartbeat, AskToRenew, AskForProgress, FinishHeartbeat) {
    let begin: BeginHeartbeat = Arc::new(|session: &mut Session, attempts| {
        ResponderSessions::begin_heartbeat(&session.instance, &mut session.registrations, &attempts)
    });
    let ask_to_renew: AskToRenew = Arc::new(move |begun| {
        Box::pin(async move {
            sessions
                .ask_to_renew(&begun.session_id, &begun.renewals)
                .await
        })
    });
    let ask_progress: AskForProgress = Arc::new(move |begun| {
        Box::pin(async move { sessions.ask_progress(&begun.session_id, &begun.sent).await })
    });
    let finish: FinishHeartbeat = Arc::new(|session: &mut Session, begun, asked| {
        ResponderSessions::finish_heartbeat(&mut session.registrations, begun, asked)
    });
    (begin, ask_to_renew, ask_progress, finish)
}

/// The instance of a Session, named when its `Hello` is read.
fn naming_instances() -> NameInstance {
    Arc::new(|token| ResponderInstance::new(session_id(), token))
}

/// Binds every responder use case to the node's Sessions.
pub fn responder_use_cases(
    sessions: &'static ResponderSessions<'static>,
    client_auth: &Arc<ClientAuth>,
    now: Arc<dyn Fn() -> SystemTime + Send + Sync>,
    open_sessions: OpenCount,
    failures: AuthFailures,
) -> ResponderUseCases {
    let authenticating = Arc::clone(client_auth);
    let authenticating_now = Arc::clone(&now);
    let authenticating_failures = failures.clone();
    let renewing = Arc::clone(client_auth);
    let (begin_claim, ask_claim, finish_claim) = claiming(sessions);
    let (begin_heartbeat, ask_to_renew, ask_progress, finish_heartbeat) = heartbeating(sessions);
    ResponderUseCases {
        terms: sessions.terms(),
        authenticate: Arc::new(move |token| {
            let auth = Arc::clone(&authenticating);
            let now = Arc::clone(&authenticating_now);
            let failures = authenticating_failures.clone();
            Box::pin(async move {
                SessionToken::authenticate(token.as_deref(), &auth, now())
                    .map_err(|rejection| failures.rejected(AuthSurface::Grpc, rejection))
            })
        }),
        instance: naming_instances(),
        renew_token: Arc::new(move |held, renewing_token| {
            let auth = Arc::clone(&renewing);
            let now = Arc::clone(&now);
            let failures = failures.clone();
            Box::pin(async move {
                held.renew(&renewing_token, &auth, now())
                    .inspect_err(|refusal| {
                        failures.refused(AuthSurface::Grpc, AuthFailureReason::of_renewal(refusal));
                    })
            })
        }),
        register: Arc::new(move |mut session: Session, request| {
            Box::pin(async move {
                let registered = sessions
                    .register(&session.instance, &mut session.registrations, request)
                    .await;
                (session, registered)
            })
        }),
        resume: Arc::new(move |mut session: Session, request| {
            Box::pin(async move {
                let resumed = sessions
                    .resume(&session.instance, &mut session.registrations, request)
                    .await;
                (session, resumed)
            })
        }),
        deregister: Arc::new(move |mut session: Session, reg_id| {
            Box::pin(async move {
                let deregistered = sessions
                    .deregister(&mut session.registrations, &reg_id)
                    .await;
                (session, deregistered)
            })
        }),
        stopped: Arc::new(move |mut session: Session, attempt| {
            Box::pin(async move {
                let told = sessions
                    .stopped_attempt(&session.instance, &mut session.registrations, &attempt)
                    .await;
                (session, told)
            })
        }),
        types: declaring_types(sessions),
        streams: declaring_streams(sessions),
        open: Arc::new(move |claimed| {
            Box::pin(async move { sessions.open_claimed(claimed).await })
        }),
        time_left: Arc::new(move |claimed| sessions.time_left(claimed)),
        reopen: reopening_queue_watches(sessions),
        draw_report_id: Arc::new(move || sessions.draw_report_id()),
        sessions: open_sessions,
        record_result: recording_results(sessions),
        book_result: booking_results(),
        begin_claim,
        ask_claim,
        finish_claim,
        begin_heartbeat,
        ask_to_renew,
        ask_progress,
        finish_heartbeat,
    }
}

#[cfg(test)]
#[path = "use_cases_test.rs"]
mod use_cases_test;
