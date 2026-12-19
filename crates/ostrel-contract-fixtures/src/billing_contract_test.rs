use ostrel_gateway_proto::canonical_descriptor_set::{ContentHash, canonicalize};
use ostrel_gateway_proto::identifiers::OpId;
use ostrel_sdk::{Client, Ctx, HandlerError, HandlersError, Serve};

use super::*;
use crate::example_contract::{self, QuotesCreateError, QuotesHandler, QuotesPriceError};

struct Biller;

impl InvoicesHandler for Biller {
    fn issue(
        &self,
        _ctx: Ctx,
        request: IssueRequest,
    ) -> impl Future<Output = Result<Invoice, HandlerError<InvoicesIssueError>>> + Send {
        std::future::ready(Ok(Invoice {
            number: request.order_id,
        }))
    }
}

struct Pricing;

impl QuotesHandler for Pricing {
    fn create(
        &self,
        _ctx: Ctx,
        _request: example_contract::pb::Quote,
    ) -> impl Future<
        Output = Result<example_contract::pb::QuoteResponse, HandlerError<QuotesCreateError>>,
    > + Send {
        std::future::ready(Ok(example_contract::pb::QuoteResponse { total: 0 }))
    }

    fn price(
        &self,
        _ctx: Ctx,
        _request: example_contract::pb::quote::Line,
    ) -> impl Future<
        Output = Result<example_contract::pb::QuoteResponse, HandlerError<QuotesPriceError>>,
    > + Send {
        std::future::ready(Ok(example_contract::pb::QuoteResponse { total: 0 }))
    }
}

#[test]
fn the_op_constant_of_the_second_contract_is_an_op_id_of_its_package() {
    assert_eq!(Invoices::ISSUE, "acme.billing.v1.Invoices/Issue");
    assert_eq!(
        Invoices::ISSUE
            .parse::<OpId>()
            .expect("an op id")
            .package()
            .to_string(),
        "acme.billing.v1"
    );
}

#[test]
fn the_embedded_descriptor_set_of_the_second_contract_hashes_to_its_content_hash() {
    let canonical = canonicalize(DESCRIPTOR_SET).expect("the embedded set is canonical");

    assert_eq!(canonical.as_bytes(), DESCRIPTOR_SET);
    assert_eq!(
        canonical.content_hash(),
        &CONTENT_HASH
            .parse::<ContentHash>()
            .expect("the embedded content hash is a content hash")
    );
}

#[test]
fn the_two_contracts_are_two_contracts() {
    assert_ne!(CONTENT_HASH, example_contract::CONTENT_HASH);
    assert_ne!(DESCRIPTOR_SET, example_contract::DESCRIPTOR_SET);
}

#[test]
fn a_handler_of_the_second_contract_serves_its_op_under_its_own_contract() {
    let handlers = Biller
        .handlers()
        .expect("the ops of a generated stub are op ids");

    assert_eq!(
        handlers.ops().map(ToString::to_string).collect::<Vec<_>>(),
        ["acme.billing.v1.Invoices/Issue"]
    );
    assert_eq!(handlers.content_hash().as_str(), CONTENT_HASH);
    assert_eq!(handlers.descriptor_set(), DESCRIPTOR_SET);
}

#[test]
fn the_handlers_of_two_packages_are_not_one_handlers_value() {
    let orders = Pricing
        .handlers()
        .expect("the ops of a generated stub are op ids");
    let billing = Biller
        .handlers()
        .expect("the ops of a generated stub are op ids");

    let error = orders
        .and(billing)
        .expect_err("one registration belongs to one contract");

    assert_eq!(
        error,
        HandlersError::DifferentContracts {
            ours: example_contract::CONTENT_HASH
                .parse()
                .expect("a content hash"),
            theirs: CONTENT_HASH.parse().expect("a content hash"),
        }
    );
}

/// The way a program serves two packages: one registration per contract, on the one session of one client.
fn serving_both(
    client: &Client,
    quotes: Pricing,
    invoices: Biller,
) -> Result<Serve, HandlersError> {
    Ok(client
        .serve(quotes.handlers()?)
        .group("pricing")
        .capacity(4)
        .and_serve(invoices.handlers()?)
        .group("billing")
        .capacity(2))
}

#[test]
fn two_generated_handler_traits_of_two_packages_are_declared_on_one_serve() {
    let declared: fn(&Client, Pricing, Biller) -> Result<Serve, HandlersError> = serving_both;

    let _ = declared;
}

#[test]
fn the_client_the_hook_wrote_makes_the_call_of_its_op_from_a_message_of_its_own_module() {
    let issued: fn(&Client, IssueRequest) -> InvoicesIssueCall =
        |client, request| InvoicesClient::new(client).issue(request);

    let _ = issued;
}
