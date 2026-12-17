//! A call an HTTP caller makes past a quota is `429` and says which quota refused it, what it allows and when it
//! allows the next call, in the `RateLimit-Policy` and `RateLimit` fields.

use crate::http_support::{JSON, Request, Web, client_token, http_listener, web_url};
use crate::quotas::{CALL_TIMEOUT, CREATE, SLOW_RATE, quota_options, rate_quota};
use crate::support::{Test, accepted, cluster_with, create_call};
use ostrel_e2e::config_options::ConfigOptions;

/// The mutations that fail it: the quota is not named in the headers, or the headers are written for a call
/// no quota refused.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_refused_by_a_rate_quota_over_http_carries_the_policy_and_the_reset() -> Test {
    let mut options = quota_options(
        1,
        &rate_quota("per-client", CREATE, SLOW_RATE, 1, "exact"),
        ConfigOptions::default(),
    );
    options.extra.more_listeners = vec![http_listener(&Web::of_clients())];
    let cluster = cluster_with(options).await?;
    let caller = cluster.client(0).await?;
    let _spent = accepted(&caller, create_call("spends-the-burst", CALL_TIMEOUT)?).await?;
    let token = client_token(&cluster).await?;
    let url = web_url(&cluster)?;

    let answer = Request::post(&format!("{url}/v1/ops/{CREATE}"))
        .bearer(&token)
        .body(
            JSON,
            br#"{"orderId":"refused","sku":"A-1","quantity":1}"#.to_vec(),
        )
        .send()
        .await?;

    assert_eq!(
        answer.status,
        429,
        "{}",
        String::from_utf8_lossy(&answer.body)
    );
    assert_eq!(answer.header("ostrel-outcome"), Some("THROTTLED"));
    assert_eq!(
        answer.header("ratelimit-policy"),
        Some("\"per-client\";q=1;w=1000")
    );
    let retry_after = answer.header("retry-after").ok_or("no Retry-After")?;
    assert_eq!(
        answer.header("ratelimit"),
        Some(format!("\"per-client\";r=0;t={retry_after}").as_str())
    );
    Ok(())
}
