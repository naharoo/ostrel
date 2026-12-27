//! The responder every scenario calls: a warehouse whose handlers do what the request they are given says.
//!
//! The behaviour is in the `order_id` of the request, so that a scenario scripts a handler that runs in
//! another process with nothing but the call it makes.

use std::future::Future;
use std::sync::Arc;

use ostrel_contract_fixtures::billing_contract::{
    InvoicesHandler, InvoicesIssueError, pb as billing,
};
use ostrel_contract_fixtures::example_contract::{
    NoticesAnnounceError, NoticesConfirmError, NoticesHandler, OrdersAmendError, OrdersCancelError,
    OrdersCreateError, OrdersHandler, OrdersMoveError, OrdersReserveError, OrdersRestockError,
    OrdersTrackError, pb,
};
use ostrel_sdk::{Ctx, DeclaredReply, Handled, Handler, HandlerError, Handlers, HandlersError};

use ostrel_contract_fixtures::broadcast_contract::{self, Notices, pb as broadcast};
use ostrel_contract_fixtures::shipping_contract::{self, Shipments, pb as shipping};
use prost::Message as _;

use crate::gates::Gates;

/// The carrier the declared error of the shipping contract names.
pub const CARRIER: &str = "e2e-carrier";
/// The type of an error the shipping contract does not declare, which exists in it as a message.
const UNLISTED_ERROR: &str = "acme.shipping.v1.Label";
/// Bytes that are not a protobuf message at all: a field number of zero.
const UNDECODABLE: [u8; 3] = [0x00, 0x00, 0x00];
/// The message of the declared error a refused order fails with.
pub const REFUSAL_MESSAGE: &str = "the shelf is empty";
/// The message of the retryable declared error a warehouse fails with.
pub const RETRY_MESSAGE: &str = "the shelf is being recounted";

/// What `Behaviour::ReportsTwice` reports, each report once its gate is released.
pub const FIRST_PERCENT: u8 = 30;
pub const FIRST_REPORT: &str = "the shelves are being counted";
pub const SECOND_PERCENT: u8 = 60;
pub const SECOND_REPORT: &str = "the shelves are counted";

/// The gate a notice of `value` waits at, which a scenario releases to let its branches answer.
pub fn notice_gate(value: u32) -> String {
    format!("notice-{value}")
}

/// The id that scripts what a handler does with a notice of `value`: a notice of zero is answered at once, any
/// other waits at its own gate. The id is what the responder says it started, so two notices of two values start
/// as two events.
pub fn notice_order(value: u32) -> String {
    if value == 0 {
        Behaviour::Answer.order_id("notice-0")
    } else {
        Behaviour::Gate(notice_gate(value)).order_id(&format!("notice-{value}"))
    }
}

/// What a handler does with the call it is given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Behaviour {
    /// Answers at once.
    Answer,
    /// Never answers.
    Hang,
    /// Says `cancelled` once the call is cancelled, and answers once the named gate is released, so that
    /// a scenario decides when the answer of a call that was cancelled arrives.
    AfterCancelled(String),
    /// Says `cancelled` once the first attempt of a call is cancelled or stopped, and answers once the named gate
    /// is released; every other attempt answers at once.
    AfterCancelledOnFirstAttempt(String),
    /// Answers once the named gate is released.
    Gate(String),
    /// Answers once the named gate is released, or says `cancelled` and returns if the attempt is stopped:
    /// a stop that came before the handler started is seen first, whatever state the gate is in.
    GateUnlessStopped(String),
    /// Panics with the marker once the named gate is released.
    PanicAfterGate { gate: String, marker: String },
    /// Reports its progress once the `report` gate is released, then answers once the `finish` gate is released,
    /// or says `cancelled` and returns if the attempt is stopped first.
    ReportsProgress { report: String, finish: String },
    /// Reports its progress once the `first` gate is released and again once the `second` gate is released, then
    /// answers once the `finish` gate is released, or says `cancelled` and returns if the attempt is stopped first.
    ReportsTwice {
        first: String,
        second: String,
        finish: String,
    },
    /// Panics with the named marker.
    Panic(String),
    /// Panics with the named marker on the first attempt of a call, and answers on every other.
    PanicOnFirstAttempt(String),
    /// Answers with the error the op declares. Only the shipping ops can reply this way; any other op
    /// answers.
    DeclaredError,
    /// Answers with the error the op declares, marked retryable and carrying a message. Only the shipping ops can
    /// reply this way; any other op answers.
    RetryableDeclaredError,
    /// Answers with an error type the op does not declare. Only the shipping ops can reply this way.
    UndeclaredError,
    /// Answers with bytes that are no response of the op. Only the shipping ops can reply this way.
    UndecodableReply,
    /// Fails with an error the handler cannot name as one of the op's declared errors, as a handler does
    /// that hit a database error. Only the shipping ops can fail this way.
    Fail,
    /// Ends `Invoices/Issue` with `HandlerError::undeclared`, through `?` on the error of its own work. Any
    /// other op answers.
    FailsUndeclared,
    /// Fails the first attempt with the declared error of `Orders/Create` marked retryable, and answers every
    /// other attempt. Only `Orders/Create` can reply this way; any other op answers.
    RetryableOnFirstAttempt,
    /// Fails with the declared error of `Orders/Create`, not retryable, carrying a message. Any other op
    /// answers.
    Refuse,
    /// Waits for the cancel and returns its cancellation. Only `Orders/Create` can reply this way; any other
    /// op answers once the call is cancelled.
    ReturnCancelled,
    /// Reports what it reads of its context, then answers.
    ReadContext,
    /// Returns its cancellation at once, though nothing cancelled the call. Only `Orders/Create` can reply this
    /// way; any other op answers.
    CancelsUnasked,
}

impl Behaviour {
    /// The `order_id` that scripts this behaviour, tagged so that its start can be told from another's.
    pub fn order_id(&self, tag: &str) -> String {
        match self {
            Self::Answer => format!("answer:{tag}"),
            Self::Hang => format!("hang:{tag}"),
            Self::AfterCancelled(name) => format!("after-cancelled:{name}:{tag}"),
            Self::AfterCancelledOnFirstAttempt(name) => {
                format!("after-cancelled-first:{name}:{tag}")
            }
            Self::Gate(name) => format!("gate:{name}:{tag}"),
            Self::GateUnlessStopped(name) => format!("gate-unless-stopped:{name}:{tag}"),
            Self::PanicAfterGate { gate, marker } => format!("panic-gate:{gate}:{marker}:{tag}"),
            Self::ReportsProgress { report, finish } => {
                format!("reports:{report}:{finish}:{tag}")
            }
            Self::ReportsTwice {
                first,
                second,
                finish,
            } => format!("reports-twice:{first}:{second}:{finish}:{tag}"),
            Self::Panic(marker) => format!("panic:{marker}:{tag}"),
            Self::PanicOnFirstAttempt(marker) => format!("panic-first:{marker}:{tag}"),
            Self::DeclaredError => format!("declared:{tag}"),
            Self::RetryableDeclaredError => format!("declared-retryable:{tag}"),
            Self::UndeclaredError => format!("undeclared:{tag}"),
            Self::UndecodableReply => format!("undecodable:{tag}"),
            Self::Fail => format!("fail:{tag}"),
            Self::FailsUndeclared => format!("fails-undeclared:{tag}"),
            Self::RetryableOnFirstAttempt => format!("retryable-first:{tag}"),
            Self::Refuse => format!("refuse:{tag}"),
            Self::ReturnCancelled => format!("returns-cancelled:{tag}"),
            Self::ReadContext => format!("reads-context:{tag}"),
            Self::CancelsUnasked => format!("cancels-unasked:{tag}"),
        }
    }

    /// The behaviour an `order_id` scripts, which is [`Behaviour::Answer`] for one that scripts none.
    pub fn of(order_id: &str) -> Self {
        let mut parts = order_id.splitn(3, ':');
        match (parts.next(), parts.next()) {
            (Some("hang"), _) => Self::Hang,
            (Some("after-cancelled"), Some(name)) => Self::AfterCancelled(name.to_owned()),
            (Some("after-cancelled-first"), Some(name)) => {
                Self::AfterCancelledOnFirstAttempt(name.to_owned())
            }
            (Some("gate"), Some(name)) => Self::Gate(name.to_owned()),
            (Some("gate-unless-stopped"), Some(name)) => Self::GateUnlessStopped(name.to_owned()),
            (Some("panic-gate"), Some(gate)) => Self::PanicAfterGate {
                gate: gate.to_owned(),
                marker: parts
                    .next()
                    .and_then(|rest| rest.split(':').next())
                    .unwrap_or_default()
                    .to_owned(),
            },
            (Some("reports"), Some(report)) => Self::ReportsProgress {
                report: report.to_owned(),
                finish: parts
                    .next()
                    .and_then(|rest| rest.split(':').next())
                    .unwrap_or_default()
                    .to_owned(),
            },
            (Some("reports-twice"), Some(first)) => {
                let mut rest = parts.next().unwrap_or_default().split(':');
                Self::ReportsTwice {
                    first: first.to_owned(),
                    second: rest.next().unwrap_or_default().to_owned(),
                    finish: rest.next().unwrap_or_default().to_owned(),
                }
            }
            (Some("panic"), Some(marker)) => Self::Panic(marker.to_owned()),
            (Some("panic-first"), Some(marker)) => Self::PanicOnFirstAttempt(marker.to_owned()),
            (Some("declared-retryable"), _) => Self::RetryableDeclaredError,
            (Some("declared"), _) => Self::DeclaredError,
            (Some("undeclared"), _) => Self::UndeclaredError,
            (Some("undecodable"), _) => Self::UndecodableReply,
            (Some("fail"), _) => Self::Fail,
            (Some("fails-undeclared"), _) => Self::FailsUndeclared,
            (Some("retryable-first"), _) => Self::RetryableOnFirstAttempt,
            (Some("refuse"), _) => Self::Refuse,
            (Some("returns-cancelled"), _) => Self::ReturnCancelled,
            (Some("reads-context"), _) => Self::ReadContext,
            (Some("cancels-unasked"), _) => Self::CancelsUnasked,
            _other => Self::Answer,
        }
    }
}

const BY_GROUP: &str = "by-group";

impl Behaviour {
    /// The id that scripts each of `scripts` for the group it names, tagged so that its start can be told from
    /// another's: a Broadcast reaches every group with the one id, and a group the id does not name answers.
    /// Neither `;` nor `=` may appear in a group or the tag.
    pub fn by_group(tag: &str, scripts: &[(&str, &Behaviour)]) -> String {
        let segments: Vec<String> = scripts
            .iter()
            .map(|(group, behaviour)| format!("{group}={}", behaviour.order_id(tag)))
            .collect();
        format!("{BY_GROUP};{}", segments.join(";"))
    }

    /// The behaviour `order_id` scripts for a responder of `group`: what [`Behaviour::by_group`] scripted for
    /// it, or what [`Behaviour::of`] reads from an id that names no group.
    pub fn of_group(order_id: &str, group: &str) -> Self {
        let Some(segments) = order_id
            .strip_prefix(BY_GROUP)
            .and_then(|rest| rest.strip_prefix(';'))
        else {
            return Self::of(order_id);
        };
        segments
            .split(';')
            .filter_map(|segment| segment.split_once('='))
            .find_map(|(named, script)| (named == group).then(|| Self::of(script)))
            .unwrap_or(Self::Answer)
    }
}

impl Behaviour {
    /// Whether a handler scripted this way panics on attempt number `attempt` of a call.
    pub fn panics_on_attempt(&self, attempt: u32) -> bool {
        match self {
            Self::Panic(_) | Self::PanicAfterGate { .. } => true,
            Self::PanicOnFirstAttempt(_marker) => attempt == 1,
            Self::Answer
            | Self::Hang
            | Self::AfterCancelled(_)
            | Self::AfterCancelledOnFirstAttempt(_)
            | Self::Gate(_)
            | Self::GateUnlessStopped(_)
            | Self::ReportsProgress { .. }
            | Self::ReportsTwice { .. }
            | Self::DeclaredError
            | Self::RetryableDeclaredError
            | Self::UndeclaredError
            | Self::UndecodableReply
            | Self::Fail
            | Self::FailsUndeclared
            | Self::RetryableOnFirstAttempt
            | Self::Refuse
            | Self::ReturnCancelled
            | Self::ReadContext
            | Self::CancelsUnasked => false,
        }
    }
}

impl Behaviour {
    /// Whether a handler scripted this way waits for the cancel of attempt number `attempt` of a call before it
    /// answers.
    pub fn waits_for_cancel_on_attempt(&self, attempt: u32) -> bool {
        match self {
            Self::AfterCancelled(_) | Self::ReturnCancelled => true,
            Self::AfterCancelledOnFirstAttempt(_name) => attempt == 1,
            Self::Answer
            | Self::Hang
            | Self::Gate(_)
            | Self::GateUnlessStopped(_)
            | Self::ReportsProgress { .. }
            | Self::ReportsTwice { .. }
            | Self::Panic(_)
            | Self::PanicAfterGate { .. }
            | Self::PanicOnFirstAttempt(_)
            | Self::DeclaredError
            | Self::RetryableDeclaredError
            | Self::UndeclaredError
            | Self::UndecodableReply
            | Self::Fail
            | Self::FailsUndeclared
            | Self::RetryableOnFirstAttempt
            | Self::Refuse
            | Self::ReadContext
            | Self::CancelsUnasked => false,
        }
    }
}

/// The message a handler reports: the same for every call, except that a Broadcast scripted by group tells the
/// group, so that the reports of two groups differ.
pub fn reported_message(order_id: &str, group: &str) -> String {
    if order_id.starts_with(BY_GROUP) {
        format!("half way in {group}")
    } else {
        "half way".to_owned()
    }
}

/// Says that a handler started or ended, in a way the test that started this responder can read.
pub type Report = Arc<dyn Fn(&str, &str) + Send + Sync>;

/// A warehouse that serves the ops of the orders and billing contracts. An op that sets an idempotency key reads
/// it from the `order_id` that also scripts what the handler does, so a duplicate repeats the same script.
#[derive(Clone)]
pub struct Warehouse {
    /// The group the responder serves in, which the id of a Broadcast may script a behaviour for.
    pub group: String,
    pub gates: Gates,
    pub report: Report,
}

impl Warehouse {
    #[expect(
        clippy::panic,
        reason = "a scenario scripts a handler that panics, to see what the caller is told of it"
    )]
    async fn behave(&self, ctx: &Ctx, order_id: &str) {
        (self.report)("started", order_id);
        let behaviour = Behaviour::of_group(order_id, &self.group);
        if let Behaviour::PanicOnFirstAttempt(marker) = &behaviour
            && behaviour.panics_on_attempt(ctx.attempt().get())
        {
            panic!("{marker}");
        }
        let waits_for_cancel = behaviour.waits_for_cancel_on_attempt(ctx.attempt().get());
        match behaviour {
            Behaviour::Hang => std::future::pending().await,
            Behaviour::AfterCancelled(name) | Behaviour::AfterCancelledOnFirstAttempt(name) => {
                if waits_for_cancel {
                    self.wait_for_the_cancel(ctx, order_id, &name).await;
                }
            }
            Behaviour::Gate(name) => self.gates.wait(&name).await,
            Behaviour::GateUnlessStopped(name) => {
                tokio::select! {
                    biased;
                    _stopped = ctx.cancelled() => (self.report)("cancelled", order_id),
                    () = self.gates.wait(&name) => {}
                }
            }
            Behaviour::ReportsProgress { report, finish } => {
                self.gates.wait(&report).await;
                ctx.progress(Some(50), &reported_message(order_id, &self.group));
                tokio::select! {
                    () = self.gates.wait(&finish) => {}
                    _stopped = ctx.cancelled() => (self.report)("cancelled", order_id),
                }
            }
            Behaviour::ReportsTwice {
                first,
                second,
                finish,
            } => {
                for (gate, percent, message) in [
                    (&first, FIRST_PERCENT, FIRST_REPORT),
                    (&second, SECOND_PERCENT, SECOND_REPORT),
                ] {
                    self.gates.wait(gate).await;
                    ctx.progress(Some(percent), message);
                }
                tokio::select! {
                    () = self.gates.wait(&finish) => {}
                    _stopped = ctx.cancelled() => (self.report)("cancelled", order_id),
                }
            }
            Behaviour::Panic(marker) => panic!("{marker}"),
            Behaviour::PanicAfterGate { gate, marker } => {
                self.gates.wait(&gate).await;
                panic!("{marker}");
            }
            Behaviour::ReturnCancelled => {
                ctx.cancelled().await;
                (self.report)("cancelled", order_id);
            }
            Behaviour::ReadContext => (self.report)("context", &context_of(ctx, order_id)),
            Behaviour::Answer
            | Behaviour::PanicOnFirstAttempt(_)
            | Behaviour::DeclaredError
            | Behaviour::RetryableDeclaredError
            | Behaviour::UndeclaredError
            | Behaviour::UndecodableReply
            | Behaviour::Fail
            | Behaviour::FailsUndeclared
            | Behaviour::RetryableOnFirstAttempt
            | Behaviour::Refuse
            | Behaviour::CancelsUnasked => {}
        }
        (self.report)("finished", order_id);
    }

    async fn wait_for_the_cancel(&self, ctx: &Ctx, order_id: &str, gate: &str) {
        let stopped = ctx.cancelled().await;
        (self.report)("cancelled", order_id);
        (self.report)("stopped", &format!("{order_id}: {stopped}"));
        self.gates.wait(gate).await;
    }
}

/// What a handler read of its context, in a line the scenario that scripted it compares whole.
fn context_of(ctx: &Ctx, order_id: &str) -> String {
    let attempt_deadline = ctx.attempt_deadline();
    format!(
        "{order_id}: errors={} attempt_deadline={} is_the_deadline={}",
        ctx.declared_errors().join(","),
        if attempt_deadline.is_some() {
            "set"
        } else {
            "none"
        },
        attempt_deadline == Some(ctx.deadline()),
    )
}

/// What the ops that declare `InsufficientStock` fail with for the call they are given, as the order id scripts
/// it; `stock` makes the op's own union of the error.
fn create_failure<E>(
    ctx: &Ctx,
    order_id: &str,
    stock: fn(pb::InsufficientStock) -> E,
) -> Option<HandlerError<E>> {
    let out_of_stock = || {
        HandlerError::declared(stock(pb::InsufficientStock {
            sku: "A-1".to_owned(),
            available: 0,
        }))
    };
    match Behaviour::of(order_id) {
        Behaviour::RetryableOnFirstAttempt if ctx.attempt().get() == 1 => Some(
            out_of_stock()
                .retryable()
                .with_message(RETRY_MESSAGE.to_owned()),
        ),
        Behaviour::Refuse => Some(out_of_stock().with_message(REFUSAL_MESSAGE.to_owned())),
        Behaviour::ReturnCancelled | Behaviour::CancelsUnasked => Some(ctx.cancelled_error()),
        Behaviour::RetryableOnFirstAttempt
        | Behaviour::Answer
        | Behaviour::Hang
        | Behaviour::AfterCancelled(_)
        | Behaviour::AfterCancelledOnFirstAttempt(_)
        | Behaviour::Gate(_)
        | Behaviour::GateUnlessStopped(_)
        | Behaviour::PanicAfterGate { .. }
        | Behaviour::ReportsProgress { .. }
        | Behaviour::ReportsTwice { .. }
        | Behaviour::Panic(_)
        | Behaviour::PanicOnFirstAttempt(_)
        | Behaviour::DeclaredError
        | Behaviour::RetryableDeclaredError
        | Behaviour::UndeclaredError
        | Behaviour::UndecodableReply
        | Behaviour::Fail
        | Behaviour::FailsUndeclared
        | Behaviour::ReadContext => None,
    }
}

/// The number of the label the warehouse prints for a parcel.
pub fn label_number(parcel_id: &str) -> String {
    format!("LBL-{parcel_id}")
}

/// What a shipping op answers for the parcel it is given, as the parcel id scripts it.
pub fn shipping_reply(parcel_id: &str) -> Handled {
    match Behaviour::of(parcel_id) {
        Behaviour::DeclaredError => Handled::Declared(DeclaredReply::new(
            "acme.shipping.v1.CarrierUnavailable",
            shipping::CarrierUnavailable {
                carrier: CARRIER.to_owned(),
            }
            .encode_to_vec(),
        )),
        Behaviour::RetryableDeclaredError => Handled::Declared(
            DeclaredReply::new(
                "acme.shipping.v1.CarrierUnavailable",
                shipping::CarrierUnavailable {
                    carrier: CARRIER.to_owned(),
                }
                .encode_to_vec(),
            )
            .retryable()
            .with_message(RETRY_MESSAGE.to_owned()),
        ),
        Behaviour::UndeclaredError => Handled::Declared(DeclaredReply::new(
            UNLISTED_ERROR,
            shipping::Label::default().encode_to_vec(),
        )),
        Behaviour::UndecodableReply => Handled::Response(UNDECODABLE.to_vec()),
        Behaviour::Fail => Handled::Undeclared {
            description: format!("the handler failed on {parcel_id}"),
        },
        Behaviour::Answer
        | Behaviour::Hang
        | Behaviour::AfterCancelled(_)
        | Behaviour::AfterCancelledOnFirstAttempt(_)
        | Behaviour::Gate(_)
        | Behaviour::GateUnlessStopped(_)
        | Behaviour::ReportsProgress { .. }
        | Behaviour::ReportsTwice { .. }
        | Behaviour::Panic(_)
        | Behaviour::PanicAfterGate { .. }
        | Behaviour::PanicOnFirstAttempt(_)
        | Behaviour::FailsUndeclared
        | Behaviour::RetryableOnFirstAttempt
        | Behaviour::Refuse
        | Behaviour::ReturnCancelled
        | Behaviour::ReadContext
        | Behaviour::CancelsUnasked => Handled::Response(
            shipping::Label {
                number: label_number(parcel_id),
            }
            .encode_to_vec(),
        ),
    }
}

/// The error of the handler's own work that its op does not declare.
fn storage_unavailable(order_id: &str) -> Result<(), std::io::Error> {
    Err(std::io::Error::other(format!(
        "storage unavailable for {order_id}"
    )))
}

/// The `order_id` of a call to `Invoices/Issue` whose handler reports how long it ran, as `handled <order_id>
/// <nanoseconds>`, so that a benchmark can tell a call's time from its handler's. Such a call is answered at once.
pub fn timed_order_id(tag: &str) -> String {
    format!("{TIMED}{tag}")
}

const TIMED: &str = "timed:";

/// The number of the receipt the warehouse issues for a notice.
pub fn receipt_number(notice_id: &str) -> String {
    format!("RCPT-{notice_id}")
}

/// The number of the invoice the warehouse issues for an order.
pub fn invoice_number(order_id: &str) -> String {
    format!("INV-{order_id}")
}

impl Warehouse {
    /// The handlers of the shipping ops, which reply as the parcel id of each call scripts. They are written
    /// by hand, not through the generated trait, because a responder of the trait can answer only what the
    /// op declares.
    pub fn shipping_handlers(&self) -> Result<Handlers, HandlersError> {
        let handlers = [
            Shipments::DISPATCH,
            Shipments::ROUTE,
            Shipments::WEIGH,
            Shipments::SORT,
        ]
        .into_iter()
        .map(|op| {
            let warehouse = self.clone();
            Handler::of(op, move |ctx, payload| {
                let warehouse = warehouse.clone();
                Box::pin(async move { warehouse.ship(ctx, payload).await })
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
        Handlers::new(
            shipping_contract::DESCRIPTOR_SET,
            shipping_contract::CONTENT_HASH,
            handlers,
        )
    }

    /// The handlers of the broadcast ops, which answer with a receipt for the notice they are given once the
    /// behaviour its id scripts has run.
    pub fn broadcast_handlers(&self) -> Result<Handlers, HandlersError> {
        let handlers = [
            Notices::ANNOUNCE,
            Notices::PROBE,
            Notices::CONFIRM,
            Notices::REPLICATE,
            Notices::REMIND,
            Notices::ALERT,
        ]
        .into_iter()
        .map(|op| {
            let warehouse = self.clone();
            Handler::of(op, move |ctx, payload| {
                let warehouse = warehouse.clone();
                Box::pin(async move { warehouse.notify(ctx, payload).await })
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
        Handlers::new(
            broadcast_contract::DESCRIPTOR_SET,
            broadcast_contract::CONTENT_HASH,
            handlers,
        )
    }

    async fn notify(&self, ctx: Ctx, payload: Vec<u8>) -> Handled {
        let notice = match broadcast::Notice::decode(payload.as_slice()) {
            Ok(notice) => notice,
            Err(source) => {
                return Handled::Undeclared {
                    description: format!("the request is no notice: {source}"),
                };
            }
        };
        self.behave(&ctx, &notice.notice_id).await;
        Handled::Response(
            broadcast::Receipt {
                number: receipt_number(&notice.notice_id),
            }
            .encode_to_vec(),
        )
    }

    async fn ship(&self, ctx: Ctx, payload: Vec<u8>) -> Handled {
        let parcel = match shipping::Parcel::decode(payload.as_slice()) {
            Ok(parcel) => parcel,
            Err(source) => {
                return Handled::Undeclared {
                    description: format!("the request is no parcel: {source}"),
                };
            }
        };
        self.behave(&ctx, &parcel.parcel_id).await;
        shipping_reply(&parcel.parcel_id)
    }
}

impl Warehouse {
    /// `work`, and for the order id of [`timed_order_id`] a report, once it is done, of how long it took: the time of a
    /// handler as the handler's own process saw it.
    pub async fn timed<T>(&self, order_id: &str, work: impl Future<Output = T>) -> T {
        if !order_id.starts_with(TIMED) {
            return work.await;
        }
        let began = tokio::time::Instant::now();
        let done = work.await;
        (self.report)(
            "handled",
            &format!("{order_id} {}", began.elapsed().as_nanos()),
        );
        done
    }
}

impl InvoicesHandler for Warehouse {
    async fn issue(
        &self,
        ctx: Ctx,
        request: billing::IssueRequest,
    ) -> Result<billing::Invoice, HandlerError<InvoicesIssueError>> {
        self.timed(&request.order_id, async {
            self.behave(&ctx, &request.order_id).await;
            if Behaviour::of(&request.order_id) == Behaviour::FailsUndeclared {
                storage_unavailable(&request.order_id)?;
            }
            Ok(billing::Invoice {
                number: invoice_number(&request.order_id),
            })
        })
        .await
    }
}

impl Warehouse {
    /// What the ops that take an order and answer with it do: the behaviour the order id scripts, then its
    /// answer or its failure.
    async fn serve_order<E>(
        &self,
        ctx: Ctx,
        request: pb::CreateOrderRequest,
        stock: fn(pb::InsufficientStock) -> E,
    ) -> Result<pb::CreateOrderResponse, HandlerError<E>> {
        self.behave(&ctx, &request.order_id).await;
        if let Some(failure) = create_failure(&ctx, &request.order_id, stock) {
            if matches!(Behaviour::of(&request.order_id), Behaviour::ReturnCancelled) {
                (self.report)("returned cancelled", &request.order_id);
            }
            return Err(failure);
        }
        Ok(pb::CreateOrderResponse {
            order_id: request.order_id,
        })
    }
}

impl Warehouse {
    async fn serve_notice(&self, ctx: Ctx, request: pb::Total) -> pb::Total {
        self.behave(&ctx, &notice_order(request.value)).await;
        request
    }
}

impl NoticesHandler for Warehouse {
    async fn announce(
        &self,
        ctx: Ctx,
        request: pb::Total,
    ) -> Result<pb::Total, HandlerError<NoticesAnnounceError>> {
        Ok(self.serve_notice(ctx, request).await)
    }

    async fn confirm(
        &self,
        ctx: Ctx,
        request: pb::Total,
    ) -> Result<pb::Total, HandlerError<NoticesConfirmError>> {
        Ok(self.serve_notice(ctx, request).await)
    }
}

impl OrdersHandler for Warehouse {
    async fn create(
        &self,
        ctx: Ctx,
        request: pb::CreateOrderRequest,
    ) -> Result<pb::CreateOrderResponse, HandlerError<OrdersCreateError>> {
        self.serve_order(ctx, request, OrdersCreateError::InsufficientStock)
            .await
    }

    async fn amend(
        &self,
        ctx: Ctx,
        request: pb::CreateOrderRequest,
    ) -> Result<pb::CreateOrderResponse, HandlerError<OrdersAmendError>> {
        self.serve_order(ctx, request, OrdersAmendError::InsufficientStock)
            .await
    }

    async fn restock(
        &self,
        ctx: Ctx,
        request: pb::CreateOrderRequest,
    ) -> Result<pb::CreateOrderResponse, HandlerError<OrdersRestockError>> {
        self.serve_order(ctx, request, OrdersRestockError::InsufficientStock)
            .await
    }

    async fn cancel(
        &self,
        ctx: Ctx,
        request: pb::CancelOrderRequest,
    ) -> Result<pb::Acknowledgement, HandlerError<OrdersCancelError>> {
        self.behave(&ctx, &request.order_id).await;
        Ok(pb::Acknowledgement {})
    }

    async fn reserve(
        &self,
        ctx: Ctx,
        request: pb::ReserveRequest,
    ) -> Result<pb::Acknowledgement, HandlerError<OrdersReserveError>> {
        if let Some(reservation_id) = &request.reservation_id {
            self.behave(&ctx, reservation_id).await;
        }
        Ok(pb::Acknowledgement {})
    }

    fn track(
        &self,
        _ctx: Ctx,
        request: pb::TrackRequest,
    ) -> impl Future<Output = Result<pb::Acknowledgement, HandlerError<OrdersTrackError>>> + Send
    {
        (self.report)("started", &format!("sequence:{}", request.sequence));
        std::future::ready(Ok(pb::Acknowledgement {}))
    }

    async fn r#move(
        &self,
        ctx: Ctx,
        request: pb::CancelOrderRequest,
    ) -> Result<pb::Acknowledgement, HandlerError<OrdersMoveError>> {
        self.behave(&ctx, &request.order_id).await;
        Ok(pb::Acknowledgement {})
    }
}

#[cfg(test)]
#[path = "warehouse_test.rs"]
mod warehouse_test;
