//! The responder API of the spec, compiled so that it cannot drift from the sdk. The text between the markers
//! is the example the spec shows.

use std::error::Error;
use std::time::Duration;

use ostrel_contract_fixtures::example_contract::{
    FeedChatError, FeedHandler, FeedSyncError, FeedWatchError, Quotes, QuotesCreateError,
    QuotesHandler, QuotesPriceError, pb,
};
use ostrel_sdk::{Client, Ctx, HandlerError, Incoming, Sender};

struct Prices {
    stock: u32,
}

impl Prices {
    async fn available(&self) -> Result<u32, std::io::Error> {
        tokio::task::yield_now().await;
        Ok(self.stock)
    }
}

struct Feed;

impl Feed {
    async fn next(&self) -> Option<pb::OrderEvent> {
        tokio::task::yield_now().await;
        None
    }
}

#[expect(
    dead_code,
    reason = "the example is compiled to show the api and is not run"
)]
async fn serve(ostrel: Client) -> Result<(), Box<dyn Error>> {
    // spec:begin
    struct MyQuotes {
        stock: Prices,
    }

    impl QuotesHandler for MyQuotes {
        async fn create(
            &self,
            ctx: Ctx,
            request: pb::Quote,
        ) -> Result<pb::QuoteResponse, HandlerError<QuotesCreateError>> {
            // ctx.call_id(), ctx.attempt(), ctx.idempotency_key(), ctx.deadline(),
            // ctx.client(), ctx.user(), ctx.tenant(), ctx.metadata(), ctx.forwarded_token(),
            // ctx.attempt_deadline(), ctx.declared_errors()
            tracing::info!("attempt {:?} of {}", ctx.attempt(), ctx.call_id());
            let available = self.stock.available().await?;
            if request.line.is_some_and(|line| line.quantity > available) {
                return Err(
                    QuotesCreateError::InsufficientStock(pb::InsufficientStock::default()).into(),
                );
            }
            Ok(pb::QuoteResponse::default())
        }

        async fn price(
            &self,
            ctx: Ctx,
            _line: pb::quote::Line,
        ) -> Result<pb::QuoteResponse, HandlerError<QuotesPriceError>> {
            for step in 0..10u8 {
                if ctx.is_cancelled() {
                    return Err(ctx.cancelled_error()); // reports CANCELLED when the node asked for the cancel
                }
                ctx.progress(Some(step * 10), "pricing"); // counts for progress_interval
                self.stock.available().await?;
            }
            Ok(pb::QuoteResponse::default())
        }
    }

    // streaming handlers: each pattern has the signature of its shape
    struct MyFeed {
        feed: Feed,
    }

    impl FeedHandler for MyFeed {
        async fn watch(
            &self,
            ctx: Ctx,
            request: pb::CancelOrderRequest,
            out: Sender<pb::OrderEvent>,
        ) -> Result<(), HandlerError<FeedWatchError>> {
            tracing::info!("watching {} for {}", request.order_id, ctx.call_id());
            while let Some(event) = self.feed.next().await {
                out.send(event).await?; // send awaits credits
            }
            Ok(())
        }

        async fn sync(
            &self,
            _ctx: Ctx,
            mut items: Incoming<pb::OrderEvent>,
        ) -> Result<pb::Digest, HandlerError<FeedSyncError>> {
            let mut events = 0;
            while let Some(item) = items.next().await {
                item?; // taking an item grants the caller credit for the next
                events += 1;
            }
            Ok(pb::Digest { events }) // the stream ends when the caller half-closes
        }

        async fn chat(
            &self,
            _ctx: Ctx,
            mut items: Incoming<pb::OrderEvent>,
            out: Sender<pb::OrderEvent>,
        ) -> Result<(), HandlerError<FeedChatError>> {
            while let Some(item) = items.next().await {
                out.send(item?).await?;
            }
            Ok(())
        }
    }

    ostrel
        .serve(
            MyQuotes {
                stock: Prices { stock: 8 },
            }
            .handlers(),
        )
        .group("billing")
        .only(&[Quotes::CREATE, Quotes::PRICE]) // optional subset
        .capacity(8)
        .drain_timeout(Duration::from_secs(60))
        .label("zone", "eu-west-1a")
        .and_serve(MyFeed { feed: Feed }.handlers())
        .group("billing")
        .capacity(8)
        .run()
        .await?;
    // spec:end
    Ok(())
}

fn main() {}
