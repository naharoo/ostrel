//! What the scenarios of the HTTP edge share: a node with an HTTP listener beside its gRPC listeners, the forms
//! contract, a Responder written by hand that holds its calls, and the requests a caller makes.

use std::error::Error;

use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::config_options::{Authz, ClientSpec, ConfigOptions};
use ostrel_e2e::issuer::Issuer;
use ostrel_e2e::node_config::{CLIENT_ID, CLIENT_SECRET, Extra};
use ostrel_e2e::raw_client::RawClient;
use ostrel_proto::ostrel::gateway::v1::{
    AppError, AttemptRef, Invocation, Register, Result as WireResult, SessionClientFrame,
    result as wire_result, session_client_frame, session_server_frame,
};
use ostrel_testkit::forms_contract::{self, Bookings, pb};
use prost::Message as _;
use reqwest::{Method, Response, header};

use crate::session::{Answer, Session, frame, grant_credits, next_frame, open, register};
use crate::support::{Test, cluster_with, options};
use crate::user_support::user_auth_lines;

/// The name of the HTTP listener of the node.
pub(crate) const WEB: &str = "web";
/// The origin a browser page of the public API is served from.
pub(crate) const SITE: &str = "https://app.acme.com";
/// How long a request waits for its call before it is answered `202`: every call the scenarios hold is longer.
const SHORT_SYNC_WAIT: &str = "50ms";
/// A wait no scenario reaches: the request of a call waits for its answer, however long the machine takes.
pub(crate) const SYNC_WAIT_NO_DELAY_REACHES: &str = "1h";
/// The key `Idempotency-Key` carries on the calls of the scenarios that deduplicate.
pub(crate) const KEY: &str = "booking-key-1";

/// The client the cluster registers besides the usual one, which no `call` rule admits when `denying_others`.
pub(crate) const OTHER_CLIENT: &str = "e2e-other";
pub(crate) const OTHER_SECRET: &str = "other-secret";

/// What a scenario varies of the node it starts.
pub(crate) struct Web<'a> {
    /// Whether the HTTP listener requires a client token, and `Authorization` carries it.
    pub(crate) require_client_auth: bool,
    /// Whether the HTTP listener answers a cross-origin call from [`SITE`].
    pub(crate) cors: bool,
    /// The identity provider the nodes trust for end users, if the scenario has user tokens.
    pub(crate) idp: Option<&'a Issuer>,
    /// `http.max_sync_wait` of the listener.
    pub(crate) sync_wait: &'a str,
    /// `http.max_body_bytes` of the listener, if the scenario sets one.
    pub(crate) body_limit: Option<&'a str>,
    /// Whether the cluster registers [`OTHER_CLIENT`] and lets only the usual client call.
    pub(crate) denying_others: bool,
}

impl<'a> Web<'a> {
    /// A listener that requires a client token, whose requests wait for their call for no time worth naming.
    pub(crate) fn of_clients() -> Self {
        Self {
            require_client_auth: true,
            cors: false,
            idp: None,
            sync_wait: SHORT_SYNC_WAIT,
            body_limit: None,
            denying_others: false,
        }
    }

    /// A public listener, which a user token alone calls.
    pub(crate) fn of_users(idp: &'a Issuer) -> Self {
        Self {
            require_client_auth: false,
            idp: Some(idp),
            ..Self::of_clients()
        }
    }

    pub(crate) fn across_origins(self) -> Self {
        Self { cors: true, ..self }
    }

    pub(crate) fn waiting(self, sync_wait: &'a str) -> Self {
        Self { sync_wait, ..self }
    }

    pub(crate) fn denying_others(self) -> Self {
        Self {
            denying_others: true,
            ..self
        }
    }

    pub(crate) fn limiting_bodies_to(self, body_limit: &'a str) -> Self {
        Self {
            body_limit: Some(body_limit),
            ..self
        }
    }
}

pub(crate) fn http_listener(web: &Web<'_>) -> String {
    let limit = web.body_limit.map_or_else(String::new, |limit| {
        format!("\n      max_body_bytes: {limit}")
    });
    let cors = if web.cors {
        format!("\n      cors:\n        allowed_origins: [\"{SITE}\"]\n        max_age: 10m")
    } else {
        String::new()
    };
    format!(
        "  - name: {WEB}\n    kind: http\n    bind: 127.0.0.1:0\n    require_client_auth: {}\n    http:\n      max_sync_wait: {}{limit}{cors}",
        web.require_client_auth, web.sync_wait
    )
}

/// A listener of the `private` label, which only an op of that label needs a listener for.
const PRIVATE_LISTENER: &str =
    "  - name: private\n    kind: grpc\n    bind: 127.0.0.1:0\n    expose: [private]";

/// A cluster of one node with the forms contract pushed, whose listeners are `internal` (gRPC, client token
/// required), `private` (gRPC) and [`WEB`] (HTTP).
pub(crate) async fn cluster_of_forms(web: &Web<'_>) -> Result<Cluster, Box<dyn Error>> {
    cluster_of_forms_on(web, options(1)).await
}

/// As [`cluster_of_forms`], on the nodes `base` describes.
pub(crate) async fn cluster_of_forms_on(
    web: &Web<'_>,
    base: ClusterOptions,
) -> Result<Cluster, Box<dyn Error>> {
    let mut extra = Extra {
        more_listeners: vec![http_listener(web), PRIVATE_LISTENER.to_owned()],
        ..base.extra
    };
    if web.denying_others {
        extra.options = ConfigOptions {
            clients: vec![
                ConfigOptions::default().clients.remove(0),
                ClientSpec::with_secret(OTHER_CLIENT, OTHER_SECRET)?,
            ],
            authz: Authz {
                call: Authz::clients_only(&[CLIENT_ID]),
                ..Authz::default()
            },
            ..ConfigOptions::default()
        };
    }
    if let Some(idp) = web.idp {
        extra.auth_lines.extend(user_auth_lines(idp, &["subject"]));
    }
    let cluster = cluster_with(ClusterOptions { extra, ..base }).await?;
    let pushed = cluster
        .push_everywhere(0, forms_contract::PACKAGE, forms_contract::DESCRIPTOR_SET)
        .await?;
    assert_eq!(pushed.status, 200, "{:?}", pushed.body);
    Ok(cluster)
}

pub(crate) fn web_url(cluster: &Cluster) -> Result<String, Box<dyn Error>> {
    web_url_of(cluster, 0)
}

/// The base URL of the HTTP listener of `node`.
pub(crate) fn web_url_of(cluster: &Cluster, node: usize) -> Result<String, Box<dyn Error>> {
    cluster
        .node(node)
        .listener_endpoint(WEB, "http")
        .ok_or_else(|| "the node did not say which port it took for the HTTP listener".into())
}

/// A client token of the cluster, as the token endpoint of the data listener grants it.
pub(crate) async fn client_token(cluster: &Cluster) -> Result<String, Box<dyn Error>> {
    Ok(
        RawClient::connect(&cluster.node(0).data_endpoint(), CLIENT_ID, CLIENT_SECRET)
            .await?
            .token()
            .to_owned(),
    )
}

/// A Responder of the forms contract: a Session that serves the ops of it and holds every call it is handed
/// until the scenario answers it.
pub(crate) struct HoldingResponder {
    session: Session,
}

fn forms_registration(ops: &[&str]) -> Register {
    Register {
        reg_ref: "forms".to_owned(),
        group: "forms".to_owned(),
        ops: ops.iter().map(|op| (*op).to_owned()).collect(),
        capacity: 64,
        descriptor_set: forms_contract::DESCRIPTOR_SET.to_vec(),
        descriptor_hash: forms_contract::CONTENT_HASH.to_owned(),
        ..Register::default()
    }
}

impl HoldingResponder {
    /// A Responder of `ops` on node 0 that has granted the node `credits` invocations.
    pub(crate) async fn serving(
        cluster: &Cluster,
        ops: &[&str],
        credits: u32,
    ) -> Result<Self, Box<dyn Error>> {
        Self::serving_on(cluster, 0, ops, credits).await
    }

    /// As [`HoldingResponder::serving`], on `node`.
    pub(crate) async fn serving_on(
        cluster: &Cluster,
        node: usize,
        ops: &[&str],
        credits: u32,
    ) -> Result<Self, Box<dyn Error>> {
        let mut session = open(&cluster.raw_client(node).await?).await?;
        let Answer::Registered(registered) =
            register(&mut session, forms_registration(ops)).await?
        else {
            return Err("the registration of the forms Responder was refused".into());
        };
        grant_credits(&mut session, &registered.reg_id, credits).await?;
        Ok(Self { session })
    }

    /// The next invocation the node hands this Responder; the acknowledgements of its results and the
    /// cancellations of its attempts, which a scenario does not read, come first or after it as the node
    /// orders them.
    pub(crate) async fn invocation(&mut self) -> Result<Invocation, Box<dyn Error>> {
        loop {
            let handed = next_frame(&mut self.session).await?;
            if let session_server_frame::Frame::Invocation(invocation) = handed {
                return Ok(invocation);
            }
            if !matches!(
                handed,
                session_server_frame::Frame::ResultAck(_) | session_server_frame::Frame::Cancel(_)
            ) {
                return Err(format!("the session was handed {handed:?}, not an invocation").into());
            }
        }
    }

    /// Answers `attempt` with a `Confirmation` of `booking_id` and `note`.
    pub(crate) async fn confirm(
        &mut self,
        attempt: &AttemptRef,
        booking_id: &str,
        note: &str,
    ) -> Test {
        self.session
            .send(confirmation(attempt, booking_id, note))
            .await?;
        Ok(())
    }

    /// Ends `attempt` with a failure of the handler.
    pub(crate) async fn fail(&mut self, attempt: &AttemptRef) -> Test {
        self.session
            .send(crate::user_support::failure_result(attempt))
            .await?;
        Ok(())
    }

    /// Ends `attempt` with the declared error `Refused` of `reason`.
    pub(crate) async fn refuse(&mut self, attempt: &AttemptRef, reason: &str) -> Test {
        self.session
            .send(frame(session_client_frame::Frame::Result(WireResult {
                r#ref: Some(attempt.clone()),
                result: Some(wire_result::Result::AppError(AppError {
                    r#type: "acme.forms.v1.Refused".to_owned(),
                    payload: pb::Refused {
                        reason: reason.to_owned(),
                    }
                    .encode_to_vec(),
                    retryable: false,
                    message: reason.to_owned(),
                })),
            })))
            .await?;
        Ok(())
    }

    /// Every frame the node wrote this Responder before it acknowledged a heartbeat sent now: the node serves
    /// one Session's frames in order.
    pub(crate) async fn frames_so_far(
        &mut self,
    ) -> Result<Vec<session_server_frame::Frame>, Box<dyn Error>> {
        crate::session::heartbeat_acked(&mut self.session).await
    }
}

fn confirmation(attempt: &AttemptRef, booking_id: &str, note: &str) -> SessionClientFrame {
    frame(session_client_frame::Frame::Result(WireResult {
        r#ref: Some(attempt.clone()),
        result: Some(wire_result::Result::Payload(
            pb::Confirmation {
                booking_id: booking_id.to_owned(),
                note: note.to_owned(),
            }
            .encode_to_vec(),
        )),
    }))
}

/// The ops of the forms contract a Responder serves in the scenarios that call over HTTP.
pub(crate) const SERVED_OPS: [&str; 2] = [Bookings::BOOK, Bookings::HOLD];

/// The seconds of 2026-01-02T03:04:05Z since the epoch.
const AT_SECONDS: i64 = 1_767_323_045;

/// A booking, in the binary form a gRPC caller sends and the JSON form an HTTP caller sends, that mean the same.
pub(crate) fn booking(booking_id: &str) -> pb::Booking {
    pb::Booking {
        booking_id: booking_id.to_owned(),
        amount: 12.5,
        at: Some(prost_types::Timestamp {
            seconds: AT_SECONDS,
            nanos: 0,
        }),
        hold: Some(prost_types::Duration {
            seconds: 3,
            nanos: 0,
        }),
        extra: Some(prost_types::Any {
            type_url: "type.googleapis.com/google.protobuf.Duration".to_owned(),
            value: prost_types::Duration {
                seconds: 7,
                nanos: 0,
            }
            .encode_to_vec(),
        }),
        blob: vec![1, 2, 3],
    }
}

pub(crate) fn booking_json(booking_id: &str) -> String {
    format!(
        r#"{{"bookingId":"{booking_id}","amount":12.5,"at":"2026-01-02T03:04:05Z","hold":"3s","extra":{{"@type":"type.googleapis.com/google.protobuf.Duration","value":"7s"}},"blob":"AQID"}}"#
    )
}

pub(crate) const JSON: &str = "application/json";
pub(crate) const PROTOBUF: &str = "application/x-protobuf";

static NULL: serde_json::Value = serde_json::Value::Null;

/// The member of `document` at the JSON pointer `pointer`, `null` where the document has none.
pub(crate) fn at<'a>(document: &'a serde_json::Value, pointer: &str) -> &'a serde_json::Value {
    document.pointer(pointer).unwrap_or(&NULL)
}

/// One request of a caller of the HTTP listener, as a browser or `curl` would write it.
pub(crate) struct Request {
    builder: reqwest::RequestBuilder,
}

impl Request {
    pub(crate) fn new(method: Method, url: &str) -> Self {
        Self {
            builder: reqwest::Client::new().request(method, url),
        }
    }

    pub(crate) fn post(url: &str) -> Self {
        Self::new(Method::POST, url)
    }

    pub(crate) fn get(url: &str) -> Self {
        Self::new(Method::GET, url)
    }

    pub(crate) fn header(mut self, name: &str, value: &str) -> Self {
        self.builder = self.builder.header(name, value);
        self
    }

    pub(crate) fn bearer(self, token: &str) -> Self {
        self.header("authorization", &format!("Bearer {token}"))
    }

    pub(crate) fn body(mut self, content_type: &str, body: Vec<u8>) -> Self {
        self.builder = self
            .builder
            .header(header::CONTENT_TYPE, content_type)
            .body(body);
        self
    }

    pub(crate) async fn send(self) -> Result<HttpAnswer, Box<dyn Error>> {
        HttpAnswer::of(self.builder.send().await?).await
    }

    /// As [`Request::send`], for a body that may end without its terminator: what was read is the answer, and
    /// the way the body ended is said by [`HttpAnswer::cut`].
    pub(crate) async fn send_whatever_the_body_comes_to(
        self,
    ) -> Result<HttpAnswer, Box<dyn Error>> {
        HttpAnswer::of_partial(self.builder.send().await?).await
    }
}

/// What the listener answered, read whole.
#[derive(Debug)]
pub(crate) struct HttpAnswer {
    pub(crate) status: u16,
    headers: header::HeaderMap,
    pub(crate) body: Vec<u8>,
    /// How the body ended where it did not end whole.
    pub(crate) cut: Option<String>,
}

impl HttpAnswer {
    async fn of_partial(mut response: Response) -> Result<Self, Box<dyn Error>> {
        let mut body = Vec::new();
        let mut cut = None;
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => body.extend_from_slice(&chunk),
                Ok(None) => break,
                Err(error) => {
                    cut = Some(format!("{error:?}"));
                    break;
                }
            }
        }
        Ok(Self {
            status: response.status().as_u16(),
            headers: response.headers().clone(),
            body,
            cut,
        })
    }

    async fn of(response: Response) -> Result<Self, Box<dyn Error>> {
        Ok(Self {
            status: response.status().as_u16(),
            headers: response.headers().clone(),
            body: response.bytes().await?.to_vec(),
            cut: None,
        })
    }

    /// The value of the header `name`, which the answer sends once.
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        let mut values = self.headers.get_all(name).iter();
        let first = values.next()?;
        assert!(values.next().is_none(), "{name} was sent twice");
        first.to_str().ok()
    }

    pub(crate) fn json(&self) -> Result<serde_json::Value, Box<dyn Error>> {
        Ok(serde_json::from_slice(&self.body)?)
    }

    pub(crate) fn call_id(&self) -> Result<&str, Box<dyn Error>> {
        self.header("ostrel-call-id")
            .ok_or_else(|| format!("the answer {self:?} names no call").into())
    }
}
