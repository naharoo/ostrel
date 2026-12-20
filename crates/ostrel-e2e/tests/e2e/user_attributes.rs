//! An attribute of a user that is an integer above 2^53 reaches a Rust Responder exactly: the
//! identity of a call carries each attribute in its type, so the 64-bit integer an issuer's claim maps to is not
//! turned into a double on the way and the call is not refused for it.

use std::error::Error;
use std::time::Duration;

use ostrel_contract_fixtures::passport_contract::{
    Passports, PassportsGreetError, PassportsHandler, PassportsReserveError, PassportsStampError,
    PassportsVouchError, pb,
};
use ostrel_e2e::cluster::ClusterOptions;
use ostrel_e2e::issuer::Issuer;
use ostrel_e2e::node_config::Extra;
use ostrel_e2e::raw_client::RawClient;
use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_gateway_proto::ostrel::gateway::v1::OutcomeCode as WireCode;
use ostrel_sdk::{AttributeValue, Ctx, HandlerError};
use prost::Message as _;
use serde_json::json;
use tokio::sync::oneshot;

use crate::admission::header_frame;
use crate::support::{Test, accepted_call_id, cluster_with, final_of, options};
use crate::user_support::{claims, header_for, user_auth_lines, with_claim};

/// Answers each op with the attributes the call's user had, as text, in the visit id of its pass.
struct Reporting;

fn told(ctx: &Ctx) -> pb::Pass {
    let attributes = ctx.user().and_then(|user| user.attributes());
    let text = |name: &str| match attributes.and_then(|all| all.get(name)) {
        Some(AttributeValue::Int(number)) => format!("int:{number}"),
        Some(AttributeValue::String(text)) => format!("string:{text}"),
        Some(other) => format!("other:{other:?}"),
        None => "absent".to_owned(),
    };
    pb::Pass {
        visit_id: format!("uid={} subject={}", text("uid"), text("subject")),
    }
}

impl PassportsHandler for Reporting {
    #[expect(
        clippy::unused_async_trait_impl,
        reason = "the handler of the trait is async and this one awaits nothing"
    )]
    async fn greet(
        &self,
        ctx: Ctx,
        _request: pb::Visit,
    ) -> Result<pb::Pass, HandlerError<PassportsGreetError>> {
        Ok(told(&ctx))
    }

    #[expect(
        clippy::unused_async_trait_impl,
        reason = "the handler of the trait is async and this one awaits nothing"
    )]
    async fn reserve(
        &self,
        ctx: Ctx,
        _request: pb::Visit,
    ) -> Result<pb::Pass, HandlerError<PassportsReserveError>> {
        Ok(told(&ctx))
    }

    #[expect(
        clippy::unused_async_trait_impl,
        reason = "the handler of the trait is async and this one awaits nothing"
    )]
    async fn stamp(
        &self,
        ctx: Ctx,
        _request: pb::Visit,
    ) -> Result<pb::Pass, HandlerError<PassportsStampError>> {
        Ok(told(&ctx))
    }

    #[expect(
        clippy::unused_async_trait_impl,
        reason = "the handler of the trait is async and this one awaits nothing"
    )]
    async fn vouch(
        &self,
        ctx: Ctx,
        _request: pb::Visit,
    ) -> Result<pb::Pass, HandlerError<PassportsVouchError>> {
        Ok(told(&ctx))
    }
}

async fn greeted_as(caller: &RawClient, token: &str) -> Result<(WireCode, String), Box<dyn Error>> {
    let mut call = caller.invoke();
    call.send(header_frame(header_for(Passports::GREET, "v-1", token)))
        .await?;
    accepted_call_id(&mut call).await?;
    let done = final_of(&mut call).await?;
    let outcome = done.outcome.ok_or("the call has no outcome")?;
    Ok((
        outcome.code(),
        pb::Pass::decode(done.payload.as_slice())?.visit_id,
    ))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_users_integer_attribute_of_two_to_the_63_minus_1_reaches_a_rust_responder_exactly()
-> Test {
    let idp = Issuer::start().await?;
    let extra = Extra {
        auth_lines: user_auth_lines(&idp, &["subject"])
            .into_iter()
            .map(|line| {
                line.replace(
                    "tenant: claims.tenant",
                    "tenant: claims.tenant\n          uid: claims.uid",
                )
            })
            .collect(),
        listener_require_client_auth: Some(false),
        ..Extra::default()
    };
    let cluster = cluster_with(ClusterOptions {
        extra,
        ..options(1)
    })
    .await?;
    let pushed = cluster
        .push_everywhere(
            0,
            ostrel_contract_fixtures::passport_contract::PACKAGE,
            ostrel_contract_fixtures::passport_contract::DESCRIPTOR_SET,
        )
        .await?;
    assert_eq!(pushed.status, 200, "{:?}", pushed.body);
    let serving_client = cluster.client(0).await?;
    let mut serving = serving_client
        .serve(Reporting.handlers()?)
        .only(&[Passports::GREET])
        .group("pass")
        .capacity(2)
        .drain_timeout(Duration::from_secs(3));
    let ready = serving.ready();
    let (stop, stopped) = oneshot::channel();
    let task = tokio::spawn(async move {
        drop(
            serving
                .run_until(async move {
                    drop(stopped.await);
                })
                .await,
        );
    });
    bounded("the responder being registered", GRACE, ready.wait()).await??;
    let caller = RawClient::without_credentials(&cluster.node(0).data_endpoint())?;
    let token_with = |uid: serde_json::Value| -> Result<String, Box<dyn Error>> {
        Ok(idp.mint(&with_claim(
            claims(&idp, "alice", Some("acme"))?,
            "uid",
            uid,
        ))?)
    };

    let beyond_a_double = greeted_as(&caller, &token_with(json!(i64::MAX))?).await?;
    let one_above_2_pow_53 =
        greeted_as(&caller, &token_with(json!(9_007_199_254_740_993_i64))?).await?;

    assert_eq!(
        beyond_a_double,
        (
            WireCode::Ok,
            format!("uid=int:{} subject=string:alice", i64::MAX)
        )
    );
    assert_eq!(
        one_above_2_pow_53,
        (
            WireCode::Ok,
            "uid=int:9007199254740993 subject=string:alice".to_owned()
        )
    );
    stop.send(()).map_err(|_gone| "the responder had stopped")?;
    bounded("the responder draining", GRACE, task).await??;
    Ok(())
}
