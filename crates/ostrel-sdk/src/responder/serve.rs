//! `ostrel.serve(...)`: the builder of a responder, and the loop that keeps it connected.

use std::future::Future;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::Duration;

use ostrel_gateway_proto::identifiers::{ContractPackage, GroupName};
use tokio::sync::oneshot;

use crate::bounds::Bounds;
use crate::codes::RejectReason;
use crate::gateway::{Gateway, RpcFailed};
use crate::responder::frames::SessionViolation;
use crate::responder::handlers::{Handlers, HandlersError, IntoHandlers};
use crate::responder::registration::{Draft, RegistrationError};
use crate::responder::registrations::Registrations;
use crate::responder::session::{Broken, Ended, Opening, Responder, Shutdown};
use crate::rpc_code::RpcCode;
use crate::time::{Moment, Time, waits};
use crate::token::TokenError;

/// How long a Session that opened with a renewed token must stay open for the node to be taken to accept that
/// token: a Session that ends `UNAUTHENTICATED` sooner, after a renewal, ends the responder.
const RENEWED_TOKEN_HELD: Duration = Duration::from_secs(60);

/// Why a responder stopped serving.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ServeError {
    #[error(transparent)]
    Handlers(#[from] HandlersError),
    #[error(transparent)]
    Registration(#[from] RegistrationError),
    #[error("the responder has no access token: {0}")]
    NoToken(TokenError),
    #[error("the node refused the session {code:?}: {message}")]
    Refused { code: RpcCode, message: String },
    #[error(
        "the node refused the registration {}: {}",
        reason.as_str_name(),
        violations.join(", ")
    )]
    RegistrationRefused {
        reason: RejectReason,
        violations: Vec<String>,
    },
    #[error(
        "the node refused the registration of `{contract}` in the group `{group}` {}: {}",
        reason.as_str_name(),
        violations.join(", ")
    )]
    OneRegistrationRefused {
        contract: ContractPackage,
        group: GroupName,
        reason: RejectReason,
        violations: Vec<String>,
    },
    #[error("the node broke the session protocol: {0}")]
    Violated(SessionViolation),
    /// What only [`Ready::wait`] answers: the responder stopped without an error before the node accepted every
    /// registration, or was dropped without being run. [`Serve::run`] and [`Serve::run_until`] never return it.
    #[error("the responder stopped before the node accepted every registration")]
    StoppedBeforeReady,
}

/// What a responder tells the program that waits for it: the node accepted every registration, or why it
/// never will.
pub(crate) type ReadySender = oneshot::Sender<Result<(), ServeError>>;

/// Completes when the node holds every registration of a responder, and fails with the reason the responder
/// ended when it ended first. It completes once: a Session that is lost later does not undo it.
#[derive(Debug)]
pub struct Ready(oneshot::Receiver<Result<(), ServeError>>);

impl Ready {
    /// Waits for the responder, which must be run meanwhile, to be registered.
    ///
    /// # Errors
    ///
    /// The error that ended the responder before it was registered, among them the node's refusal of a
    /// registration, or [`ServeError::StoppedBeforeReady`] when it stopped without one or was dropped
    /// without being run.
    pub async fn wait(self) -> Result<(), ServeError> {
        self.0.await.unwrap_or(Err(ServeError::StoppedBeforeReady))
    }
}

/// The labels of one registration: those of the whole responder it does not name itself, then its own.
fn with_responder_labels(
    responder: &[(String, String)],
    own: Vec<(String, String)>,
) -> Vec<(String, String)> {
    let mut labels: Vec<(String, String)> = responder
        .iter()
        .filter(|(name, _)| own.iter().all(|(declared, _)| declared != name))
        .cloned()
        .collect();
    labels.extend(own);
    labels
}

/// One registration the program declared: the handlers it serves, and the settings that narrow it.
struct Declared {
    handlers: Result<Handlers, HandlersError>,
    draft: Draft,
}

impl Declared {
    fn of(handlers: impl IntoHandlers) -> Self {
        Self {
            handlers: handlers.into_handlers(),
            draft: Draft::default(),
        }
    }
}

/// A responder that is built and not yet running: the handlers it serves, and the settings that can only
/// narrow what a node sends it. Nothing is checked until it runs, and nothing is sent before it is.
///
/// A responder of several contracts declares one registration per contract with [`Serve::and_serve`]; they
/// are carried by one Session. The settings below each narrow the registration declared last.
pub struct Serve {
    gateway: Arc<Gateway>,
    first: Declared,
    later: Vec<Declared>,
    responder_labels: Vec<(String, String)>,
    ready: Option<ReadySender>,
}

impl Serve {
    pub(crate) fn new(gateway: Arc<Gateway>, handlers: impl IntoHandlers) -> Self {
        Self {
            gateway,
            first: Declared::of(handlers),
            later: Vec::new(),
            responder_labels: Vec::new(),
            ready: None,
        }
    }

    /// Declares one more registration, of the handlers of another contract, which the settings that follow
    /// narrow instead of the one before. It needs a group and a capacity of its own, and shares the one
    /// Session of the others.
    #[must_use]
    pub fn and_serve(mut self, handlers: impl IntoHandlers) -> Self {
        self.later.push(Declared::of(handlers));
        self
    }

    fn draft(&mut self) -> &mut Draft {
        &mut self.later.last_mut().unwrap_or(&mut self.first).draft
    }

    /// The group the responder serves in.
    #[must_use]
    pub fn group(mut self, group: &str) -> Self {
        self.draft().group = Some(group.to_owned());
        self
    }

    /// Serves only these ops of the handlers, instead of all of them.
    #[must_use]
    pub fn only(mut self, ops: &[&str]) -> Self {
        self.draft().only = Some(ops.iter().map(|op| (*op).to_owned()).collect());
        self
    }

    /// How many invocations the responder takes on at once.
    #[must_use]
    pub fn capacity(mut self, capacity: u32) -> Self {
        self.draft().capacity = Some(capacity);
        self
    }

    /// How long a responder that shuts down waits for its handlers before it stops them.
    #[must_use]
    pub fn drain_timeout(mut self, timeout: Duration) -> Self {
        self.draft().drain_timeout = timeout;
        self
    }

    /// One label the registration declared last carries, such as its `zone`. It is in the `Register` of that
    /// registration alone.
    #[must_use]
    pub fn label(mut self, name: &str, value: &str) -> Self {
        self.draft()
            .labels
            .push((name.to_owned(), value.to_owned()));
        self
    }

    /// One label every registration of the responder carries, such as its `zone`: the runtime puts it in each
    /// `Register`, and a registration that declares the same name itself keeps its own value.
    #[must_use]
    pub fn responder_label(mut self, name: &str, value: &str) -> Self {
        self.responder_labels
            .push((name.to_owned(), value.to_owned()));
        self
    }

    /// A signal that completes once the node accepted every registration of the responder, which a program
    /// awaits before it relies on being served. It is the signal of the responder that runs: asking again
    /// replaces the one given before, which then fails as a responder that never ran does.
    ///
    /// It takes `&mut self` and not `self`: a by-value form would hand the responder back together with its
    /// signal, which reads worse than asking for the signal and then running the responder.
    pub fn ready(&mut self) -> Ready {
        let (sender, receiver) = oneshot::channel();
        self.ready = Some(sender);
        Ready(receiver)
    }

    /// Serves until a failure no other node would answer differently ends the responder.
    pub async fn run(self) -> Result<(), ServeError> {
        self.run_until(std::future::pending()).await
    }

    /// Serves until `shutdown` completes, then drains: the responder takes no more invocations, waits up to its
    /// drain timeout for its handlers, gives up its registration and closes the session.
    ///
    /// A responder that lost its session keeps reconnecting, with the backoff of the sdk, and resumes where it
    /// was.
    pub async fn run_until(
        self,
        shutdown: impl Future<Output = ()> + Send + 'static,
    ) -> Result<(), ServeError> {
        let gateway = self.gateway;
        let ready = self.ready;
        let responder_labels = self.responder_labels;
        let declared = std::iter::once(self.first)
            .chain(self.later)
            .map(|declared| {
                let mut draft = declared.draft;
                draft.labels = with_responder_labels(&responder_labels, draft.labels);
                declared.handlers.map(|handlers| (draft, handlers))
            })
            .collect::<Result<Vec<_>, HandlersError>>()
            .map_err(ServeError::from)
            .and_then(|declared| Registrations::of(declared).map_err(ServeError::from));
        let registrations = match declared {
            Ok(registrations) => registrations,
            Err(error) => {
                if let Some(ready) = ready {
                    drop(ready.send(Err(error.clone())));
                }
                return Err(error);
            }
        };
        let mut shutdown = Shutdown::new(
            shutdown,
            registrations.longest_drain_timeout(),
            gateway.time().clone(),
        );
        let mut responder = Responder::new(Arc::clone(&gateway), registrations, ready);
        let ended = drive(&gateway, &mut responder, &mut shutdown).await;
        responder.not_ready(&ended);
        ended
    }
}

async fn drive(
    gateway: &Gateway,
    responder: &mut Responder,
    shutdown: &mut Shutdown,
) -> Result<(), ServeError> {
    let mut failures = 0_u32;
    let mut unanswered = 0_u32;
    let mut renewed = false;
    let time = gateway.time();
    loop {
        let deadline = shutdown.deadline();
        if deadline.is_some_and(|deadline| !responder.has_attempts() || time.now() >= deadline) {
            return Ok(());
        }
        let Opening { hello, resuming } = responder.opening();
        let opened = tokio::select! {
            opened = async {
                if let Err(failed) = gateway.hold_token().await {
                    return Ok(Err(failed));
                }
                gateway.timed(waits::SESSION_OPEN, session_open_bound(unanswered, gateway.bounds()), gateway.session(hello)).await
            } => opened,
            () = shutdown.requested() => continue,
            () = time.sleep_until(waits::RECONNECT_DEADLINE, deadline.unwrap_or(Moment::START)), if deadline.is_some() => continue,
        };
        let Ok(opened) = opened else {
            tracing::info!(
                "no node answered the session; the responder opens it again on a new connection"
            );
            unanswered = unanswered.saturating_add(1);
            backoff(gateway, &mut failures, shutdown).await;
            continue;
        };
        unanswered = 0;
        let session_opened = time.now();
        let ended = match opened {
            Ok(stream) => responder.serve_session(stream, resuming, shutdown).await,
            Err(failed) => {
                transient(failed)?;
                backoff(gateway, &mut failures, shutdown).await;
                continue;
            }
        };
        match ended {
            Ended::Drained => return Ok(()),
            // Nothing was registered in the Session the stop interrupted, so there is nothing to tell the
            // node and nothing to wait for: the loop reads the stop from the top, which ends the responder
            // when no attempt of an earlier Session is left.
            Ended::Stopped => continue,
            Ended::Failed(error) => return Err(error),
            Ended::GoAway { wait } => {
                failures = 0;
                if !drained_of_everything(shutdown, responder) {
                    pause(time, wait, shutdown).await;
                }
            }
            Ended::Broken(broken) => {
                if responder.was_registered() {
                    failures = 0;
                }
                tracing::info!("the responder reconnects: {broken}");
                if time.now().saturating_duration_since(session_opened) >= RENEWED_TOKEN_HELD {
                    renewed = false;
                }
                match broken {
                    Broken::Rpc {
                        code: RpcCode::Unauthenticated,
                        message,
                    } => {
                        if renewed {
                            return Err(ServeError::Refused {
                                code: RpcCode::Unauthenticated,
                                message,
                            });
                        }
                        renewed = true;
                        gateway.renew_token();
                    }
                    Broken::Rpc { code, message } if !code.is_transient() => {
                        return Err(ServeError::Refused { code, message });
                    }
                    Broken::Rpc { .. }
                    | Broken::Closed
                    | Broken::Silent { .. }
                    | Broken::NoWelcome { .. }
                    | Broken::Stalled
                    | Broken::RegistrationLost => {}
                }
                if !drained_of_everything(shutdown, responder) {
                    backoff(gateway, &mut failures, shutdown).await;
                }
            }
        }
    }
}

/// How long one attempt to open a session may take after `unanswered` attempts in a row that no node answered.
///
/// A connection nobody answers never recovers by waiting, and a responder without a session serves nothing, so
/// the first attempt is given up early; each one after it waits twice as long, up to the bound of an attempt on
/// a call, so that a link that is only slow is eventually given the time it needs.
fn session_open_bound(unanswered: u32, bounds: &Bounds) -> Duration {
    bounds
        .session_open_start
        .saturating_mul(2_u32.saturating_pow(unanswered))
        .min(bounds.session_open_cap)
}

/// Whether a responder that shut down has no attempt left to wait for, so that nothing is gained by waiting
/// to reconnect.
fn drained_of_everything(shutdown: &Shutdown, responder: &Responder) -> bool {
    shutdown.requested_at().is_some() && !responder.has_attempts()
}

/// Whether a session that could not be opened is worth opening again, which only what no other attempt would
/// change is not.
fn transient(failed: RpcFailed) -> Result<(), ServeError> {
    match failed {
        RpcFailed::NoNodeAnswered | RpcFailed::Unwritten { .. } => {
            tracing::info!(
                "no node answered the opening of the session within the bound of an attempt"
            );
            Ok(())
        }
        RpcFailed::Refused { code, message } if code.is_transient() => {
            tracing::info!("the node refused the session {code:?}: {message}");
            Ok(())
        }
        RpcFailed::Refused { code, message } => Err(ServeError::Refused { code, message }),
        RpcFailed::NoToken(cause) if cause.is_transient() => {
            tracing::info!("the responder has no access token yet: {cause}");
            Ok(())
        }
        RpcFailed::NoToken(cause) => Err(ServeError::NoToken(cause)),
        RpcFailed::Violated(violation) => Err(ServeError::Refused {
            code: RpcCode::Internal,
            message: violation.to_string(),
        }),
    }
}

/// Waits the window the backoff draws for one more consecutive failure.
async fn backoff(gateway: &Gateway, failures: &mut u32, shutdown: &mut Shutdown) {
    *failures = failures.saturating_add(1);
    let failed = NonZeroU32::new(*failures).unwrap_or(NonZeroU32::MIN);
    pause(gateway.time(), gateway.backoff().after(failed), shutdown).await;
}

/// Waits, until a shutdown is requested if that comes first, and never past the moment a responder that
/// shut down stops waiting for its handlers.
async fn pause(time: &Time, wait: Duration, shutdown: &mut Shutdown) {
    let until = time.now() + wait;
    let until = shutdown
        .deadline()
        .map_or(until, |deadline| until.min(deadline));
    tokio::select! {
        () = time.sleep_until(waits::RECONNECT_BACKOFF, until) => {}
        () = shutdown.requested() => {}
    }
}

#[cfg(test)]
#[path = "serve_test.rs"]
mod serve_test;
