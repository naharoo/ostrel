//! `ostrel dev`, started as a developer starts it.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use ostrel_e2e::dev_node::DevNode;
use ostrel_e2e::responder_args::ResponderArgs;
use ostrel_e2e::responder_process::ResponderProcess;
use ostrel_e2e::wait::{GRACE, until};
use ostrel_e2e::warehouse::invoice_number;
use ostrel_sdk::{Call, Client, ClientId, ClientSecret, Completion, Config, Credentials, Endpoint};
use ostrel_testkit::billing_contract::DESCRIPTOR_SET;
use ostrel_testkit::example_contract;
use serde_json::json;

use crate::support::{
    BILLING_PACKAGE, Test, invoice_of, issue_call, node_binary, responder_binary,
};

#[tokio::test(flavor = "multi_thread")]
async fn a_dev_node_warns_before_it_listens_and_serves_a_call_from_a_caller_and_a_responder_that_hold_no_credentials()
-> Test {
    let dev = DevNode::start(&node_binary()).await?;
    let mut pushed = Vec::new();
    for (package, descriptor_set) in [
        (BILLING_PACKAGE, DESCRIPTOR_SET),
        (example_contract::PACKAGE, example_contract::DESCRIPTOR_SET),
    ] {
        let answer = reqwest::Client::new()
            .post(format!("{}/api/v1/contracts:push", dev.control_url()))
            .bearer_auth("any-token-at-all")
            .json(&json!({
                "package": package,
                "descriptor_set": BASE64.encode(descriptor_set),
                "force": false,
            }))
            .send()
            .await?;
        pushed.push(answer.status().as_u16());
    }
    let responder = ResponderProcess::start(
        &responder_binary(),
        &ResponderArgs {
            endpoint: dev.data_endpoint(),
            client_id: "anyone".to_owned(),
            secret: "no-secret-is-checked".to_owned(),
            group: "warehouse".to_owned(),
            capacity: 2,
            drain_timeout_ms: 3_000,
            shipping: false,
            broadcast: false,
            notices: false,
            token_endpoint: None,
            clock_ahead_ms: 0,
            second_group: None,
            group_label_key: None,
        },
    )?;
    let endpoint: Endpoint = dev.data_endpoint().parse()?;
    let caller = Client::connect(&Config {
        token_endpoint: endpoint.serving_tokens(),
        endpoint,
        credentials: Credentials::ClientSecret {
            client_id: "someone-else".parse::<ClientId>()?,
            secret: ClientSecret::try_from("another-secret".to_owned())?,
        },
        certificate_authority: None,
    })
    .await?;

    let served = until("the dev node serving", GRACE * 3, || async {
        let call: Call = issue_call("o-dev", GRACE).ok()?;
        match caller.call(call).await {
            Completion::Response(payload) => Some(payload),
            Completion::Declared(_) | Completion::Failed(_) => None,
        }
    })
    .await?;

    assert_eq!(pushed, [200, 200]);
    let banner = dev.banner();
    assert!(banner.starts_with("====="), "{banner:?}");
    assert!(
        banner.contains("OSTREL DEV MODE. THIS NODE IS NOT SECURE"),
        "{banner:?}"
    );
    assert_eq!(
        invoice_of(Completion::Response(served))?,
        invoice_number("o-dev")
    );
    responder.exactly("started o-dev", 1).await?;
    Ok(())
}
