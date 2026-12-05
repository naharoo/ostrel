//! The responder every scenario calls: a warehouse whose handlers do what the request they are given says.
//!
//! The behaviour is in the `order_id` of the request, so that a scenario scripts a handler that runs in
//! another process with nothing but the call it makes.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use ostrel_sdk::Ctx;
use ostrel_testkit::billing_contract::{InvoicesHandler, InvoicesIssueError, pb as billing};
use ostrel_testkit::example_contract::{
    OrdersCancelError, OrdersCreateError, OrdersHandler, OrdersMoveError, OrdersReserveError,
    OrdersTrackError, pb,
};

use crate::gates::Gates;

/// What a handler does with the call it is given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Behaviour {
    /// Answers at once.
    Answer,
    /// Answers after `Duration`, whatever happens to the call meanwhile.
    Sleep(Duration),
    /// Never answers.
    Hang,
    /// Says `cancelled` once the call is cancelled, and answers once the named gate is released, so that
    /// a scenario decides when the answer of a call that was cancelled arrives.
    AfterCancelled(String),
    /// Answers once the named gate is released.
    Gate(String),
    /// Panics with the named marker.
    Panic(String),
}

impl Behaviour {
    /// The `order_id` that scripts this behaviour, tagged so that its start can be told from another's.
    pub fn order_id(&self, tag: &str) -> String {
        match self {
            Self::Answer => format!("answer:{tag}"),
            Self::Sleep(duration) => format!("sleep:{}:{tag}", duration.as_millis()),
            Self::Hang => format!("hang:{tag}"),
            Self::AfterCancelled(name) => format!("after-cancelled:{name}:{tag}"),
            Self::Gate(name) => format!("gate:{name}:{tag}"),
            Self::Panic(marker) => format!("panic:{marker}:{tag}"),
        }
    }

    /// The behaviour an `order_id` scripts, which is [`Behaviour::Answer`] for one that scripts none.
    pub fn of(order_id: &str) -> Self {
        let mut parts = order_id.splitn(3, ':');
        match (parts.next(), parts.next()) {
            (Some("sleep"), Some(millis)) => millis.parse().map_or(Self::Answer, |millis| {
                Self::Sleep(Duration::from_millis(millis))
            }),
            (Some("hang"), _) => Self::Hang,
            (Some("after-cancelled"), Some(name)) => Self::AfterCancelled(name.to_owned()),
            (Some("gate"), Some(name)) => Self::Gate(name.to_owned()),
            (Some("panic"), Some(marker)) => Self::Panic(marker.to_owned()),
            _other => Self::Answer,
        }
    }
}

/// Says that a handler started or ended, in a way the test that started this responder can read.
pub type Report = Arc<dyn Fn(&str, &str) + Send + Sync>;

/// A warehouse that serves the ops of the orders and billing contracts a node of this release admits: the
/// ones that set no idempotency key.
#[derive(Clone)]
pub struct Warehouse {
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
        match Behaviour::of(order_id) {
            Behaviour::Answer => {}
            Behaviour::Sleep(duration) => tokio::time::sleep(duration).await,
            Behaviour::Hang => std::future::pending().await,
            Behaviour::AfterCancelled(name) => {
                let _cancelled = ctx.cancelled().await;
                (self.report)("cancelled", order_id);
                self.gates.wait(&name).await;
            }
            Behaviour::Gate(name) => self.gates.wait(&name).await,
            Behaviour::Panic(marker) => panic!("{marker}"),
        }
        (self.report)("finished", order_id);
    }
}

/// The number of the invoice the warehouse issues for an order.
pub fn invoice_number(order_id: &str) -> String {
    format!("INV-{order_id}")
}

impl InvoicesHandler for Warehouse {
    async fn issue(
        &self,
        ctx: Ctx,
        request: billing::IssueRequest,
    ) -> Result<billing::Invoice, InvoicesIssueError> {
        self.behave(&ctx, &request.order_id).await;
        Ok(billing::Invoice {
            number: invoice_number(&request.order_id),
        })
    }
}

impl OrdersHandler for Warehouse {
    async fn create(
        &self,
        ctx: Ctx,
        request: pb::CreateOrderRequest,
    ) -> Result<pb::CreateOrderResponse, OrdersCreateError> {
        self.behave(&ctx, &request.order_id).await;
        Ok(pb::CreateOrderResponse {
            order_id: request.order_id,
        })
    }

    async fn cancel(
        &self,
        ctx: Ctx,
        request: pb::CancelOrderRequest,
    ) -> Result<pb::Acknowledgement, OrdersCancelError> {
        self.behave(&ctx, &request.order_id).await;
        Ok(pb::Acknowledgement {})
    }

    fn reserve(
        &self,
        _ctx: Ctx,
        _request: pb::ReserveRequest,
    ) -> impl Future<Output = Result<pb::Acknowledgement, OrdersReserveError>> + Send {
        std::future::ready(Ok(pb::Acknowledgement {}))
    }

    fn track(
        &self,
        _ctx: Ctx,
        _request: pb::TrackRequest,
    ) -> impl Future<Output = Result<pb::Acknowledgement, OrdersTrackError>> + Send {
        std::future::ready(Ok(pb::Acknowledgement {}))
    }

    async fn r#move(
        &self,
        ctx: Ctx,
        request: pb::CancelOrderRequest,
    ) -> Result<pb::Acknowledgement, OrdersMoveError> {
        self.behave(&ctx, &request.order_id).await;
        Ok(pb::Acknowledgement {})
    }
}

#[cfg(test)]
#[path = "warehouse_test.rs"]
mod warehouse_test;
