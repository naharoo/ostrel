use ostrel_config::ListenerConfig;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{CancelRequest, GetCallRequest, cancel_request};
use tonic::{Code, Request};

use super::*;
use crate::gateway::authentication::CallerAuthentication;
use crate::gateway::test_support::{FakeNode, bearer_metadata, caller_auth, fixed_clock, listener};

fn listener_taking_no_user_token() -> CallerAuthentication {
    CallerAuthentication::new(
        ListenerConfig {
            accept_user_auth: false,
            ..listener()
        },
        caller_auth(),
        fixed_clock(),
    )
}

async fn authenticated<T>(message: T) -> Request<T> {
    let mut request = Request::new(message);
    *request.metadata_mut() = bearer_metadata().await;
    request
}

fn detail_code_of(status: &Status) -> Option<&str> {
    status
        .metadata()
        .get("ostrel-detail-code")
        .map(|code| code.to_str().expect("a code is text"))
}

#[tokio::test]
async fn a_status_read_that_names_a_user_on_a_listener_taking_no_user_token_carries_the_code() {
    let node = FakeNode::new();

    let refusal = node
        .service_authenticating(listener_taking_no_user_token())
        .get_call(
            authenticated(GetCallRequest {
                call_id: CallId::generate().to_string(),
                include_result: false,
                on_behalf_of: "a.user.jwt".to_owned(),
            })
            .await,
        )
        .await
        .expect_err("a user token is refused");

    assert_eq!(refusal.code(), Code::Unauthenticated);
    assert_eq!(detail_code_of(&refusal), Some("USER_AUTH_NOT_ACCEPTED"));
}

#[tokio::test]
async fn a_cancel_that_names_a_user_on_a_listener_taking_no_user_token_carries_the_code() {
    let node = FakeNode::new();

    let refusal = node
        .service_authenticating(listener_taking_no_user_token())
        .cancel(
            authenticated(CancelRequest {
                selector: Some(cancel_request::Selector::CallId(
                    CallId::generate().to_string(),
                )),
                reason: String::new(),
                on_behalf_of: "a.user.jwt".to_owned(),
            })
            .await,
        )
        .await
        .expect_err("a user token is refused");

    assert_eq!(refusal.code(), Code::Unauthenticated);
    assert_eq!(detail_code_of(&refusal), Some("USER_AUTH_NOT_ACCEPTED"));
}

#[tokio::test]
async fn a_status_read_refused_with_no_detail_code_carries_no_key() {
    let node = FakeNode::new();

    let refusal = node
        .service()
        .get_call(
            authenticated(GetCallRequest {
                call_id: CallId::generate().to_string(),
                include_result: false,
                on_behalf_of: "a.user.jwt".to_owned(),
            })
            .await,
        )
        .await
        .expect_err("a user token is refused");

    assert_eq!(refusal.message(), "the user token is not valid");
    assert_eq!(detail_code_of(&refusal), None);
}
