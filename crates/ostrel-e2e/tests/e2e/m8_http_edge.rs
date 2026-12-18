//! The caps of the HTTP edge over a real connection: a user past `http.max_event_streams_per_user` is told 429
//! with a `Retry-After` of one second for the event stream it asked for, while the streams it holds go on.

use ostrel_contract_fixtures::forms_contract::Bookings;
use ostrel_e2e::wait::{GRACE, bounded};
use serde_json::json;

use crate::http_support::{
    HoldingResponder, JSON, Request, SERVED_OPS, Web, at, booking_json, client_token,
    cluster_of_forms, web_url,
};
use crate::support::Test;

const EVENT_STREAM: &str = "text/event-stream";

#[tokio::test(flavor = "multi_thread")]
async fn an_event_stream_past_the_cap_of_the_user_is_told_429_with_a_retry_after_and_the_stream_held_goes_on()
-> Test {
    let cluster = cluster_of_forms(&Web::of_clients().capping_event_streams_to(1)).await?;
    let mut responder = HoldingResponder::serving(&cluster, &SERVED_OPS, 4).await?;
    let op_url = format!("{}/v1/ops/{}", web_url(&cluster)?, Bookings::HOLD);
    let token = client_token(&cluster).await?;
    let stream = |booking: &str| {
        Request::post(&op_url)
            .bearer(&token)
            .header("accept", EVENT_STREAM)
            .body(JSON, booking_json(booking).into_bytes())
            .send()
    };
    let held = stream("held");

    let driving = async {
        let invocation = responder.invocation().await?;
        let attempt = invocation.r#ref.ok_or("the invocation names no attempt")?;
        let refused = stream("past-the-cap").await?;
        responder.confirm(&attempt, "held", "done").await?;
        Ok::<_, Box<dyn std::error::Error>>(refused)
    };
    let (held, refused) = Box::pin(bounded("the two streams", GRACE * 3, async {
        tokio::try_join!(held, driving)
    }))
    .await??;

    assert_eq!(refused.status, 429, "{refused:?}");
    assert_eq!(refused.header("retry-after"), Some("1"));
    let problem = refused.json()?;
    assert_eq!(
        (
            at(&problem, "/status"),
            at(&problem, "/outcome/code"),
            at(&problem, "/outcome/executed"),
            at(&problem, "/retryAfterMs"),
        ),
        (&json!(429), &json!("THROTTLED"), &json!("NO"), &json!(1000)),
        "{problem}"
    );
    assert_eq!(held.status, 200, "{held:?}");
    assert_eq!(held.header("content-type"), Some(EVENT_STREAM));
    Ok(())
}
