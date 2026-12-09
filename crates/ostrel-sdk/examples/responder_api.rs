//! The responder API of the spec, compiled so that it cannot drift from the sdk. The text between the markers
//! is the example the spec shows.

use std::error::Error;
use std::time::Duration;

use ostrel_sdk::{Client, Ctx, HandlerError};
use ostrel_testkit::example_contract::{
    Quotes, QuotesCreateError, QuotesHandler, QuotesPriceError, pb,
};

struct Prices {
    stock: u32,
}

impl Prices {
    async fn available(&self) -> u32 {
        tokio::task::yield_now().await;
        self.stock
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
            let available = self.stock.available().await;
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
                ctx.progress(Some(step * 10), "pricing")
                    .map_err(HandlerError::undeclared)?; // counts for progress_interval
                self.stock.available().await;
            }
            Ok(pb::QuoteResponse::default())
        }
    }

    ostrel
        .serve(
            MyQuotes {
                stock: Prices { stock: 8 },
            }
            .handlers()?,
        )
        .group("billing")
        .only(&[Quotes::CREATE, Quotes::PRICE]) // optional subset
        .capacity(8)
        .drain_timeout(Duration::from_secs(60))
        .label("zone", "eu-west-1a")
        .run()
        .await?;
    // spec:end
    Ok(())
}

fn main() {}
