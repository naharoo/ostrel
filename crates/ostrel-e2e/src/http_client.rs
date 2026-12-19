//! What a caller of an HTTP listener needs: a request written the way a browser or `curl` would write it, the
//! answer read whole, and the forms contract's booking in the binary and the JSON form that mean the same.

use std::error::Error;

use ostrel_contract_fixtures::forms_contract::pb;
use prost::Message as _;
use reqwest::{Method, Response, header};

/// The seconds of 2026-01-02T03:04:05Z since the epoch.
const AT_SECONDS: i64 = 1_767_323_045;

/// A booking, in the binary form a gRPC caller sends and the JSON form an HTTP caller sends, that mean the same.
pub fn booking(booking_id: &str) -> pb::Booking {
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

pub fn booking_json(booking_id: &str) -> String {
    format!(
        r#"{{"bookingId":"{booking_id}","amount":12.5,"at":"2026-01-02T03:04:05Z","hold":"3s","extra":{{"@type":"type.googleapis.com/google.protobuf.Duration","value":"7s"}},"blob":"AQID"}}"#
    )
}

pub const JSON: &str = "application/json";
pub const PROTOBUF: &str = "application/x-protobuf";

static NULL: serde_json::Value = serde_json::Value::Null;

/// The member of `document` at the JSON pointer `pointer`, `null` where the document has none.
pub fn at<'a>(document: &'a serde_json::Value, pointer: &str) -> &'a serde_json::Value {
    document.pointer(pointer).unwrap_or(&NULL)
}

/// One request of a caller of the HTTP listener, as a browser or `curl` would write it.
pub struct Request {
    builder: reqwest::RequestBuilder,
}

impl Request {
    pub fn new(method: Method, url: &str) -> Self {
        Self {
            builder: reqwest::Client::new().request(method, url),
        }
    }

    pub fn post(url: &str) -> Self {
        Self::new(Method::POST, url)
    }

    pub fn get(url: &str) -> Self {
        Self::new(Method::GET, url)
    }

    #[must_use]
    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.builder = self.builder.header(name, value);
        self
    }

    #[must_use]
    pub fn bearer(self, token: &str) -> Self {
        self.header("authorization", &format!("Bearer {token}"))
    }

    #[must_use]
    pub fn body(mut self, content_type: &str, body: Vec<u8>) -> Self {
        self.builder = self
            .builder
            .header(header::CONTENT_TYPE, content_type)
            .body(body);
        self
    }

    pub async fn send(self) -> Result<HttpAnswer, Box<dyn Error>> {
        HttpAnswer::of(self.builder.send().await?).await
    }

    /// As [`Request::send`], for a body that may end without its terminator: what was read is the answer, and
    /// the way the body ended is said by [`HttpAnswer::cut`].
    pub async fn send_whatever_the_body_comes_to(self) -> Result<HttpAnswer, Box<dyn Error>> {
        HttpAnswer::of_partial(self.builder.send().await?).await
    }
}

/// What the listener answered, read whole.
#[derive(Debug)]
pub struct HttpAnswer {
    pub status: u16,
    headers: header::HeaderMap,
    pub body: Vec<u8>,
    /// How the body ended where it did not end whole.
    pub cut: Option<String>,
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
    pub fn header(&self, name: &str) -> Option<&str> {
        let mut values = self.headers.get_all(name).iter();
        let first = values.next()?;
        assert!(values.next().is_none(), "{name} was sent twice");
        first.to_str().ok()
    }

    pub fn json(&self) -> Result<serde_json::Value, Box<dyn Error>> {
        Ok(serde_json::from_slice(&self.body)?)
    }

    pub fn call_id(&self) -> Result<&str, Box<dyn Error>> {
        self.header("ostrel-call-id")
            .ok_or_else(|| format!("the answer {self:?} names no call").into())
    }
}
