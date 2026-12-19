//! A user token the HTTP edge refuses is counted once, by `ostrel_auth_failures_total` with the surface `http`:
//! the request ends at the edge's refusal and never reaches the admission, which would count it again.

use ostrel_contract_fixtures::forms_contract::Bookings;
use ostrel_e2e::issuer::Issuer;
use ostrel_e2e::metrics;

use crate::http_support::{JSON, Request, Web, booking_json, cluster_of_forms, web_url};
use crate::support::Test;
use crate::user_support::user_token;

const BAD_TOKEN: &str = "not.a.token";

async fn http_failures(
    cluster: &ostrel_e2e::cluster::Cluster,
) -> Result<f64, Box<dyn std::error::Error>> {
    let text = cluster.node(0).metrics().await?;
    Ok(metrics::sum(
        &metrics::parse(&text),
        "ostrel_auth_failures_total",
        &[("surface", "http")],
    ))
}

async fn call_with(
    cluster: &ostrel_e2e::cluster::Cluster,
    token: &str,
) -> Result<u16, Box<dyn std::error::Error>> {
    let url = web_url(cluster)?;
    Ok(Request::post(&format!("{url}/v1/ops/{}", Bookings::BOOK))
        .bearer(token)
        .body(JSON, booking_json("b-count").into_bytes())
        .send()
        .await?
        .status)
}

/// The mutation that fails it: the edge lets the refused request through to the admission, which counts it
/// again, and the count is two.
#[tokio::test(flavor = "multi_thread")]
async fn a_user_token_the_http_edge_refuses_is_counted_once_and_a_valid_one_is_not_counted() -> Test
{
    let idp = Issuer::start().await?;
    let cluster = cluster_of_forms(&Web::of_users(&idp)).await?;
    let before = http_failures(&cluster).await?;

    let refused = call_with(&cluster, BAD_TOKEN).await?;
    let counted_after_one = http_failures(&cluster).await?;
    let valid = call_with(&cluster, &user_token(&idp, "ann")?).await?;
    let counted_after_a_valid_one = http_failures(&cluster).await?;

    assert_eq!(refused, 401);
    assert_eq!((counted_after_one - before).to_bits(), 1.0_f64.to_bits());
    assert_ne!(valid, 401);
    assert_eq!(
        (counted_after_a_valid_one - before).to_bits(),
        1.0_f64.to_bits()
    );
    Ok(())
}
