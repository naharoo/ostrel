//! The use cases of the call lifecycle and of responder Sessions, bound to `ostrel-core`.
//!
//! The listeners hold neither the Backend nor the node's configuration: each use case is a function this
//! module builds from the parts of the node, which live as long as the process.

use std::sync::Arc;
use std::time::SystemTime;

use ostrel_auth::client::ClientAuth;
use ostrel_core::admission::AdmissionPipeline;
use ostrel_core::admission::rejection::Rejection;
use ostrel_core::attachments::Attachments;
use ostrel_core::cancellation::Cancellations;
use ostrel_core::responders::session_token::SessionToken;
use ostrel_core::responders::{ResponderInstance, ResponderSessions, SessionId};
use ostrel_edge_grpc::gateway::session::use_cases::{
    CompleteAttempt, DeclareInvocationTypes, NameInstance, ReopenQueueWatch, ResponderUseCases,
    Session,
};
use ostrel_edge_grpc::gateway::use_cases::CallUseCases;

/// The parts of a node the call use cases read, which live as long as the process.
#[derive(Clone, Copy)]
pub struct CallParts {
    pub admission: &'static AdmissionPipeline<'static>,
    pub attachments: &'static Attachments<'static>,
    pub cancellations: &'static Cancellations<'static>,
}

/// Binds every use case of the call lifecycle to the node's admission, attachments and cancellations.
pub fn call_use_cases(parts: CallParts) -> CallUseCases {
    let CallParts {
        admission,
        attachments,
        cancellations,
    } = parts;
    CallUseCases {
        admit: Arc::new(move |request| Box::pin(admission.admit(request))),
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
        cancel: Arc::new(move |party, call_id, reason| {
            Box::pin(async move { cancellations.cancel(&party, call_id, &reason).await })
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

/// The subscriptions a Session asks for again when a registration's queue watch is closed.
fn reopening_queue_watches(sessions: &'static ResponderSessions<'static>) -> ReopenQueueWatch {
    Arc::new(move |ticket, channels| {
        Box::pin(async move { sessions.reopen_queue_watch(ticket, &channels).await })
    })
}

/// The result a Session reports for one of its attempts, recorded and freed of the capacity the attempt held.
fn completing_attempts(sessions: &'static ResponderSessions<'static>) -> CompleteAttempt {
    Arc::new(move |mut session: Session, attempt, reported| {
        Box::pin(async move {
            let completed = sessions
                .complete(
                    &session.instance,
                    &mut session.registrations,
                    &attempt,
                    reported,
                )
                .await;
            (session, completed)
        })
    })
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
) -> ResponderUseCases {
    let authenticating = Arc::clone(client_auth);
    let authenticating_now = Arc::clone(&now);
    let renewing = Arc::clone(client_auth);
    ResponderUseCases {
        terms: sessions.terms(),
        authenticate: Arc::new(move |token| {
            let auth = Arc::clone(&authenticating);
            let now = Arc::clone(&authenticating_now);
            Box::pin(async move {
                let authenticated = match token {
                    Some(token) => auth
                        .validate_access_token(&token, now())
                        .map_err(Rejection::ClientTokenInvalid)?,
                    None => auth
                        .tokenless_client(now())
                        .ok_or(Rejection::ClientTokenMissing)?,
                };
                Ok(SessionToken::new(&authenticated))
            })
        }),
        instance: naming_instances(),
        renew_token: Arc::new(move |held, renewing_token| {
            let auth = Arc::clone(&renewing);
            let now = Arc::clone(&now);
            Box::pin(async move { held.renew(&renewing_token, &auth, now()) })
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
        renew: Arc::new(move |mut session: Session| {
            Box::pin(async move {
                let renewed = sessions
                    .renew(&session.instance, &mut session.registrations)
                    .await;
                (session, renewed)
            })
        }),
        rebind: Arc::new(move |mut session: Session, attempts| {
            Box::pin(async move {
                let rebound = sessions
                    .heartbeat_attempts(&session.instance, &mut session.registrations, &attempts)
                    .await;
                (session, rebound)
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
        claim: Arc::new(move |mut session: Session, reg_id| {
            Box::pin(async move {
                let claimed = sessions
                    .claim(&session.instance, &mut session.registrations, &reg_id)
                    .await;
                (session, claimed)
            })
        }),
        types: declaring_types(sessions),
        time_left: Arc::new(move |claimed| sessions.time_left(claimed)),
        reopen: reopening_queue_watches(sessions),
        draw_report_id: Arc::new(move || sessions.draw_report_id()),
        complete: completing_attempts(sessions),
    }
}

#[cfg(test)]
#[path = "use_cases_test.rs"]
mod use_cases_test;
