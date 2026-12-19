//! The limits of the token endpoint, crossed on the manual clock of the nodes and never by waiting: the nodes'
//! clock stands still between the moves of a scenario, so a burst is spent at one instant and the slot that
//! refills is reached by moving the clock to it.

use std::time::Duration;

use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::config_options::ConfigOptions;
use ostrel_e2e::metrics;
use ostrel_e2e::node_config::{CLIENT_ID, CLIENT_SECRET, Extra};
use ostrel_e2e::wait::{GRACE, bounded};

use crate::support::{Test, cluster_with, options};

const RATE_PER_SECOND: u32 = 2;
const BURST: u32 = 3;
const ONE_SLOT: Duration = Duration::from_millis(500);
const A_MICROSECOND: Duration = Duration::from_micros(1);
const A_MICROSECOND_SHORT_OF_THE_SLOT: Duration = Duration::from_micros(499_999);
const _: () = assert!(
    ONE_SLOT.as_micros() - A_MICROSECOND.as_micros() == A_MICROSECOND_SHORT_OF_THE_SLOT.as_micros()
);

#[derive(Debug, Clone, PartialEq, Eq)]
struct Answer {
    status: u16,
    retry_after: Option<String>,
    body: String,
}

fn granted() -> Answer {
    Answer {
        status: 200,
        retry_after: None,
        body: "an access token".to_owned(),
    }
}

fn refused() -> Answer {
    Answer {
        status: 429,
        retry_after: Some("1".to_owned()),
        body: r#"{"error":"temporarily_unavailable"}"#.to_owned(),
    }
}

/// One client credentials request of the registered client to the token endpoint of node 0, with the access
/// token of a grant replaced by a name so that two grants compare equal.
async fn token_request(cluster: &Cluster) -> Result<Answer, Box<dyn std::error::Error>> {
    let address = cluster.data_address(0);
    let sent = reqwest::Client::new()
        .post(format!("http://{address}/oauth2/token"))
        .form(&[
            ("grant_type", "client_credentials"),
            ("client_id", CLIENT_ID),
            ("client_secret", CLIENT_SECRET),
        ])
        .send();
    let answer = bounded("the token endpoint answering", GRACE, sent).await??;
    let status = answer.status().as_u16();
    let retry_after = answer
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .map(|value| value.to_str().map(str::to_owned))
        .transpose()?;
    let body = answer.text().await?;
    let body = if status == 200 {
        let granted: serde_json::Value = serde_json::from_str(&body)?;
        granted
            .get("access_token")
            .and(Some("an access token".to_owned()))
            .ok_or("a grant without an access token")?
    } else {
        body
    };
    Ok(Answer {
        status,
        retry_after,
        body,
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_burst_past_the_token_endpoints_limit_is_refused_and_the_slot_that_refills_is_admitted_when_the_clock_reaches_it()
-> Test {
    let mut options = options(1);
    options.extra = Extra {
        options: ConfigOptions {
            manual_clock: true,
            token_rate_per_second: Some(RATE_PER_SECOND),
            token_burst: Some(BURST),
            ..ConfigOptions::default()
        },
        ..Extra::default()
    };
    let cluster = cluster_with(options).await?;

    let mut burst = Vec::new();
    for _ in 0..BURST {
        burst.push(token_request(&cluster).await?);
    }
    let past_the_burst = token_request(&cluster).await?;
    cluster
        .advance_clock(A_MICROSECOND_SHORT_OF_THE_SLOT)
        .await?;
    let a_microsecond_short = token_request(&cluster).await?;
    cluster.advance_clock(A_MICROSECOND).await?;
    let at_the_slot = token_request(&cluster).await?;
    let after_the_slot = token_request(&cluster).await?;

    assert_eq!(burst, vec![granted(); BURST as usize]);
    assert_eq!(past_the_burst, refused());
    assert_eq!(a_microsecond_short, refused());
    assert_eq!(at_the_slot, granted());
    assert_eq!(after_the_slot, refused());
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_token_requests_a_limit_refused_are_counted_by_the_limit_and_the_grants_are_not() -> Test
{
    let mut options = options(1);
    options.extra = Extra {
        options: ConfigOptions {
            manual_clock: true,
            token_rate_per_second: Some(RATE_PER_SECOND),
            token_burst: Some(BURST),
            ..ConfigOptions::default()
        },
        ..Extra::default()
    };
    let cluster = cluster_with(options).await?;
    let name = "ostrel_token_requests_throttled_total";
    let before = metrics::parse(&cluster.node(0).metrics().await?);
    for _ in 0..BURST {
        assert_eq!(token_request(&cluster).await?, granted());
    }
    assert_eq!(token_request(&cluster).await?, refused());
    assert_eq!(token_request(&cluster).await?, refused());

    let after = metrics::parse(&cluster.node(0).metrics().await?);

    assert_eq!(
        metrics::sum(&before, name, &[("limit", "source"), ("client", "")]),
        0.0,
        "the series of the address limit shows before any refusal"
    );
    assert_eq!(
        metrics::sum(&after, name, &[("limit", "source"), ("client", "")]),
        2.0,
        "each of the two refused requests is counted once, by the limit of its address"
    );
    assert_eq!(
        metrics::sum(&after, name, &[("limit", "client")]),
        0.0,
        "the address limit refuses first, so no Client's limit was reached"
    );
    Ok(())
}
