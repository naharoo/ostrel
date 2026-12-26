//! One typed function per way the commands ask the Admin API.

use serde_json::Value;

use super::error::CtlError;
use crate::control_client::{ControlClient, Method, Reply};
use crate::terminal;

/// The largest page the Admin API gives, which a list that follows its cursors asks for.
const LARGEST_PAGE: u16 = 500;

/// How many pages a list that follows its cursors reads before it gives up.
const PAGES_BOUND: usize = 10_000;

pub(crate) struct Api<'a> {
    client: &'a ControlClient,
    pages_bound: usize,
}

impl<'a> Api<'a> {
    pub(crate) fn new(client: &'a ControlClient) -> Self {
        Self {
            client,
            pages_bound: PAGES_BOUND,
        }
    }

    /// An `Api` whose lists give up after `pages_bound` pages.
    #[cfg(test)]
    pub(crate) fn reading_at_most(self, pages_bound: usize) -> Self {
        Self {
            pages_bound,
            ..self
        }
    }

    async fn answer(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
        body: Option<&Value>,
    ) -> Result<Reply, CtlError> {
        let reply = self.client.send(method, path, query, body).await?;
        match reply.status {
            200..=299 => Ok(reply),
            400.. => Err(CtlError::from_answer(reply.status, &reply.body)),
            _ => Err(CtlError::Unexpected {
                status: reply.status,
                body: terminal::json_text(&reply.body, false),
            }),
        }
    }

    /// The JSON an answer with a success status holds.
    pub(crate) async fn call(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
        body: Option<&Value>,
    ) -> Result<Value, CtlError> {
        self.answer(method, path, query, body)
            .await
            .map(|reply| reply.body)
    }

    /// The items of a list, as one array: those of one page of `limit` items where a limit is given, those
    /// of every page otherwise.
    pub(crate) async fn list(
        &self,
        path: &str,
        query: &[(&str, &str)],
        limit: Option<u16>,
    ) -> Result<Value, CtlError> {
        let size = limit.unwrap_or(LARGEST_PAGE).to_string();
        let mut items = Vec::new();
        let mut cursor: Option<String> = None;
        for _page in 0..self.pages_bound {
            let mut asked = query.to_vec();
            asked.push(("limit", &size));
            if let Some(cursor) = &cursor {
                asked.push(("cursor", cursor));
            }
            let reply = self.answer(Method::Get, path, &asked, None).await?;
            let Some(page) = reply.body.get("items").and_then(Value::as_array) else {
                return Err(CtlError::NoItems {
                    status: reply.status,
                    body: terminal::json_text(&reply.body, false),
                });
            };
            items.extend(page.iter().cloned());
            let next = reply
                .body
                .get("next")
                .and_then(Value::as_str)
                .map(str::to_owned);
            if limit.is_some() || next.is_none() {
                return Ok(Value::Array(items));
            }
            if next == cursor {
                return Err(CtlError::RepeatedCursor {
                    cursor: next.unwrap_or_default(),
                });
            }
            cursor = next;
        }
        Err(CtlError::TooManyPages {
            pages: self.pages_bound,
        })
    }
}

#[cfg(test)]
#[path = "api_test.rs"]
mod api_test;
