//! Acceptance clause 5 of milestone M5: a client that holds a user token alone calls an op on a public HTTP
//! listener across origins, the way a browser does: a preflight no credential accompanies, then the call.

use ostrel_e2e::issuer::Issuer;
use ostrel_testkit::forms_contract::Bookings;
use reqwest::Method;

use crate::http_support::{
    HoldingResponder, JSON, Request, SERVED_OPS, SITE, Web, booking_json, cluster_of_forms, web_url,
};
use crate::support::Test;
use crate::user_support::user_token;

/// The headers a browser script may read of a cross-origin answer: without `Location` among them the `202`
/// flow works under `curl` and fails in a browser.
const EXPOSED: [&str; 9] = [
    "ostrel-call-id",
    "ostrel-outcome",
    "ostrel-attempts",
    "location",
    "retry-after",
    "ratelimit",
    "ratelimit-policy",
    "deprecation",
    "preference-applied",
];

fn listed(value: Option<&str>) -> Vec<String> {
    value
        .unwrap_or_default()
        .split(',')
        .map(|item| item.trim().to_ascii_lowercase())
        .filter(|item| !item.is_empty())
        .collect()
}

/// The mutation that fails it: the preflight reaches authentication, which refuses it `401` for it carries no
/// `Authorization`; or `Location` is left out of the exposed headers.
#[tokio::test(flavor = "multi_thread")]
async fn a_client_with_a_user_token_alone_calls_an_op_on_a_public_listener_across_origins_after_a_preflight_answered_without_authentication()
-> Test {
    let idp = Issuer::start().await?;
    let cluster = cluster_of_forms(&Web::of_users(&idp).across_origins()).await?;
    let mut responder = HoldingResponder::serving(&cluster, &SERVED_OPS, 1).await?;
    let url = web_url(&cluster)?;
    let op = format!("{url}/v1/ops/{}", Bookings::HOLD);
    let user = user_token(&idp, "alice")?;

    let preflight = Request::new(Method::OPTIONS, &op)
        .header("origin", SITE)
        .header("access-control-request-method", "POST")
        .header(
            "access-control-request-headers",
            "authorization, content-type, prefer",
        )
        .send()
        .await?;
    let stranger = Request::new(Method::OPTIONS, &op)
        .header("origin", "https://evil.example")
        .header("access-control-request-method", "POST")
        .header("access-control-request-headers", "authorization")
        .send()
        .await?;
    let call = Request::post(&op)
        .bearer(&user)
        .header("origin", SITE)
        .body(JSON, booking_json("b-1").into_bytes())
        .send()
        .await?;
    responder.invocation().await?;
    let location = call.header("location").ok_or("the 202 names no Location")?;
    let resource = Request::get(&format!("{url}{location}"))
        .bearer(&user)
        .header("origin", SITE)
        .send()
        .await?;

    assert_eq!(preflight.status, 204, "{preflight:?}");
    assert_eq!(preflight.header("access-control-allow-origin"), Some(SITE));
    assert_eq!(
        listed(preflight.header("access-control-allow-headers")),
        ["authorization", "content-type", "prefer"]
    );
    assert_eq!(
        listed(preflight.header("access-control-allow-methods")),
        ["get", "post", "options"]
            .map(|method| method.to_owned())
            .map(|m| m.to_ascii_lowercase())
    );
    assert_eq!(preflight.header("access-control-max-age"), Some("600"));
    assert_eq!(preflight.header("access-control-allow-credentials"), None);
    assert!(listed(preflight.header("vary")).contains(&"origin".to_owned()));
    assert_eq!(
        stranger.header("access-control-allow-origin"),
        None,
        "an origin nobody allowed is given no permission: {stranger:?}"
    );

    assert_eq!(call.status, 202, "{call:?}");
    assert_eq!(call.header("access-control-allow-origin"), Some(SITE));
    assert_eq!(
        listed(call.header("access-control-expose-headers")),
        EXPOSED
    );
    assert_eq!(call.header("access-control-allow-credentials"), None);
    assert_eq!(resource.status, 200, "{resource:?}");
    assert_eq!(resource.header("access-control-allow-origin"), Some(SITE));
    Ok(())
}
