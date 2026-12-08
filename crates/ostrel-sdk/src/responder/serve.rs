//! `ostrel.serve(...)`: the builder of a responder, and the loop that keeps it connected.

use std::future::Future;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::Duration;

use ostrel_proto::identifiers::{ContractPackage, GroupName};
use ostrel_proto::ostrel::gateway::v1::RejectReason;
use tokio::time::{Instant, sleep_until};
use tonic::Code;

use crate::gateway::{Gateway, RpcFailed, is_transient};
use crate::responder::frames::SessionViolation;
use crate::responder::handlers::Handlers;
use crate::responder::registration::{Draft, RegistrationError};
use crate::responder::registrations::Registrations;
use crate::responder::session::{Broken, Ended, Opening, Responder, Shutdown};
use crate::token::TokenError;

/// How long a Session that opened with a renewed token must stay open for the node to be taken to accept that
/// token: a Session that ends `UNAUTHENTICATED` sooner, after a renewal, ends the responder.
const RENEWED_TOKEN_HELD: Duration = Duration::from_secs(60);

/// Why a responder stopped serving.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ServeError {
    #[error(transparent)]
    Registration(#[from] RegistrationError),
    #[error("the responder has no access token: {0}")]
    NoToken(TokenError),
    #[error("the node refused the session {code:?}: {message}")]
    Refused { code: Code, message: String },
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
}

/// One registration the program declared: the handlers it serves, and the settings that narrow it.
struct Declared {
    handlers: Handlers,
    draft: Draft,
}

impl Declared {
    fn of(handlers: Handlers) -> Self {
        Self {
            handlers,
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
}

impl Serve {
    pub(crate) fn new(gateway: Arc<Gateway>, handlers: Handlers) -> Self {
        Self {
            gateway,
            first: Declared::of(handlers),
            later: Vec::new(),
        }
    }

    /// Declares one more registration, of the handlers of another contract, which the settings that follow
    /// narrow instead of the one before. It needs a group and a capacity of its own, and shares the one
    /// Session of the others.
    #[must_use]
    pub fn and_serve(mut self, handlers: Handlers) -> Self {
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

    /// One label the responder instance declares about itself, such as its `zone`. A Session says its labels
    /// once, so a label is declared once for all the registrations of the responder.
    #[must_use]
    pub fn label(mut self, name: &str, value: &str) -> Self {
        self.draft()
            .labels
            .push((name.to_owned(), value.to_owned()));
        self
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
        let declared = std::iter::once(self.first)
            .chain(self.later)
            .map(|declared| (declared.draft, declared.handlers))
            .collect();
        let registrations = Registrations::of(declared)?;
        let mut shutdown = Shutdown::new(shutdown, registrations.longest_drain_timeout());
        let mut responder = Responder::new(Arc::clone(&self.gateway), registrations);
        let mut failures = 0_u32;
        let mut renewed = false;
        loop {
            let deadline = shutdown.deadline();
            if deadline
                .is_some_and(|deadline| !responder.has_attempts() || Instant::now() >= deadline)
            {
                return Ok(());
            }
            let Opening { hello, resuming } = responder.opening();
            let opened = tokio::select! {
                opened = self.gateway.session(hello) => opened,
                () = shutdown.requested() => continue,
                () = sleep_until(deadline.unwrap_or_else(Instant::now)), if deadline.is_some() => continue,
            };
            let session_opened = Instant::now();
            let ended = match opened {
                Ok(stream) => {
                    responder
                        .serve_session(stream, resuming, &mut shutdown)
                        .await
                }
                Err(failed) => {
                    transient(failed)?;
                    backoff(&self.gateway, &mut failures, &mut shutdown).await;
                    continue;
                }
            };
            match ended {
                Ended::Drained => return Ok(()),
                Ended::Failed(error) => return Err(error),
                Ended::GoAway { wait } => {
                    failures = 0;
                    if !drained_of_everything(&shutdown, &responder) {
                        pause(wait, &mut shutdown).await;
                    }
                }
                Ended::Broken(broken) => {
                    if responder.was_registered() {
                        failures = 0;
                    }
                    tracing::info!("the responder reconnects: {broken}");
                    if session_opened.elapsed() >= RENEWED_TOKEN_HELD {
                        renewed = false;
                    }
                    match broken {
                        Broken::Rpc {
                            code: Code::Unauthenticated,
                            message,
                        } => {
                            if renewed {
                                return Err(ServeError::Refused {
                                    code: Code::Unauthenticated,
                                    message,
                                });
                            }
                            renewed = true;
                            self.gateway.renew_token();
                        }
                        Broken::Rpc { code, message } if !is_transient(code) => {
                            return Err(ServeError::Refused { code, message });
                        }
                        Broken::Rpc { .. }
                        | Broken::Closed
                        | Broken::Silent { .. }
                        | Broken::Stalled
                        | Broken::RegistrationLost => {}
                    }
                    if !drained_of_everything(&shutdown, &responder) {
                        backoff(&self.gateway, &mut failures, &mut shutdown).await;
                    }
                }
            }
        }
    }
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
        RpcFailed::Refused { code, message } if is_transient(code) => {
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
            code: Code::Internal,
            message: violation.to_string(),
        }),
    }
}

/// Waits the window the backoff draws for one more consecutive failure.
async fn backoff(gateway: &Gateway, failures: &mut u32, shutdown: &mut Shutdown) {
    *failures = failures.saturating_add(1);
    let failed = NonZeroU32::new(*failures).unwrap_or(NonZeroU32::MIN);
    pause(gateway.backoff().after(failed), shutdown).await;
}

/// Waits, until a shutdown is requested if that comes first, and never past the moment a responder that
/// shut down stops waiting for its handlers.
async fn pause(wait: Duration, shutdown: &mut Shutdown) {
    let until = Instant::now() + wait;
    let until = shutdown
        .deadline()
        .map_or(until, |deadline| until.min(deadline));
    tokio::select! {
        () = sleep_until(until) => {}
        () = shutdown.requested() => {}
    }
}

#[cfg(test)]
#[path = "serve_test.rs"]
mod serve_test;
