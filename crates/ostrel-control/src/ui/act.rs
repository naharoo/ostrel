//! The actions: each is the write of the Admin API that its button names, asked in process, audited with the
//! surface `ui`, and answered as a fragment that takes the place of its dialog's form. A role that lacks the
//! action is answered 403 and the refusal audited, whatever the page showed.

use axum::extract::Request;
use axum::http::header::CONTENT_TYPE;
use axum::http::{Method, StatusCode};
use axum::response::Response;
use ostrel_auth::control::ControlRole;
use serde_json::{Map, Value};

use super::access::{CSRF_HEADER, Signed, Turn};
use super::ask::{Answer, Sent, Via};
use super::pages::{ActionResult, Repeat, count_of, html};
use super::{UiState, audit, form};

/// The most the body of a contract check may be: a descriptor set is the largest thing a form sends.
const BODY_LIMIT: usize = 16 * 1024 * 1024;

/// The most the body of any other action may be: a token, a reason and a few filters.
const ACTION_BODY_LIMIT: usize = 64 * 1024;

/// A request that passed the token, the origin and the role of its action.
struct Acted {
    signed: Signed,
    via: Via,
    request: Request,
    form: Vec<(String, String)>,
    body: Vec<u8>,
    content_type: String,
}

impl Acted {
    fn field(&self, name: &str) -> String {
        form::first(&self.form, name).unwrap_or("").to_owned()
    }
}

fn fragment(
    status: StatusCode,
    tone: &'static str,
    title: &str,
    text: &str,
) -> (StatusCode, ActionResult) {
    (
        status,
        ActionResult {
            tone,
            title: title.to_owned(),
            text: text.to_owned(),
            facts: Vec::new(),
            list: Vec::new(),
            link: None,
            repeat: None,
            payload: None,
            needs: None,
        },
    )
}

fn respond(signed: Signed, (status, result): (StatusCode, ActionResult)) -> Response {
    signed.answer(html(status, &result))
}

impl UiState {
    /// Holds an action's request to the origin, the token and the role it needs, and then reads its body, which is
    /// at most `limit` bytes. A token in a header and a role are known before the body is read; a form that carries
    /// its token in its body is read first, at the same limit.
    async fn acted_within(
        &self,
        request: Request,
        needs: ControlRole,
        limit: usize,
    ) -> Result<Acted, Response> {
        let (parts, body) = request.into_parts();
        let bare = Request::from_parts(parts, axum::body::Body::empty());
        let signed = match self.identify(&bare) {
            Ok(signed) => signed,
            Err(turn @ (Turn::Anonymous { .. } | Turn::NoRole { .. })) => {
                return Err(self.turn_away(turn, &bare));
            }
        };
        let content_type = bare
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("")
            .to_owned();
        let too_large = |signed: Signed| {
            respond(
                signed,
                fragment(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "bad",
                    "Not done",
                    "The request is larger than this action takes, or could not be read. Nothing was changed.",
                ),
            )
        };
        let token_in_header = bare.headers().contains_key(CSRF_HEADER);
        let mut body = Some(body);
        let mut bytes = Vec::new();
        if !token_in_header && let Some(body) = body.take() {
            bytes = match axum::body::to_bytes(body, limit).await {
                Ok(bytes) => bytes.to_vec(),
                Err(_unreadable) => return Err(too_large(signed)),
            };
        }
        let urlencoded = content_type.starts_with("application/x-www-form-urlencoded");
        let mut fields = if urlencoded {
            form::pairs(&String::from_utf8_lossy(&bytes))
        } else {
            Vec::new()
        };
        let actor = audit::Actor::of(&self.source, &signed.principal.subject, &bare);
        if let Err(refusal) = self.check_unsafe(
            signed.session(),
            bare.headers(),
            bare.method(),
            form::first(&fields, "csrf_token"),
            &actor,
        ) {
            return Err(signed.answer(refusal));
        }
        if !signed.principal.role.holds(needs) {
            audit::denied(
                &self.audit,
                &actor,
                &format!(
                    "{} {} needs the `{needs}` role and the session grants `{}`",
                    bare.method(),
                    bare.uri().path(),
                    signed.principal.role
                ),
            );
            let mut result = fragment(
                StatusCode::FORBIDDEN,
                "bad",
                "Not allowed",
                "Nothing was changed.",
            );
            result.1.needs = Some(needs.name());
            return Err(respond(signed, result));
        }
        if let Some(body) = body {
            bytes = match axum::body::to_bytes(body, limit).await {
                Ok(bytes) => bytes.to_vec(),
                Err(_unreadable) => return Err(too_large(signed)),
            };
            if urlencoded {
                fields = form::pairs(&String::from_utf8_lossy(&bytes));
            }
        }
        Ok(Acted {
            via: self.via(&bare),
            signed,
            request: bare,
            form: fields,
            body: bytes,
            content_type,
        })
    }

    async fn acted(&self, request: Request, needs: ControlRole) -> Result<Acted, Response> {
        self.acted_within(request, needs, ACTION_BODY_LIMIT).await
    }
}

/// The text of a problem and its status as a failed action.
fn failed(answer: &Answer) -> (StatusCode, ActionResult) {
    let unconfirmed =
        answer.body.get("type").and_then(Value::as_str) == Some("urn:ostrel:control:unconfirmed");
    if unconfirmed {
        return fragment(
            answer.status,
            "warn",
            "Not confirmed",
            &format!(
                "{} The action may or may not have been applied. Do not repeat it before reading the state.",
                answer.detail()
            ),
        );
    }
    fragment(answer.status, "bad", "Not done", &answer.detail())
}

fn json_body(members: &[(&str, String)]) -> Sent {
    let object: Map<String, Value> = members
        .iter()
        .filter(|(_, value)| !value.is_empty())
        .map(|(name, value)| ((*name).to_owned(), Value::String(value.clone())))
        .collect();
    Sent {
        content_type: "application/json".to_owned(),
        bytes: Value::Object(object).to_string().into_bytes(),
    }
}

fn path_param(request: &Request, prefix: &str, suffix: &str) -> Option<String> {
    let rest = request
        .uri()
        .path()
        .strip_prefix(prefix)?
        .strip_suffix(suffix)?;
    (!rest.is_empty() && !rest.contains('/')).then(|| form::decode_segment(rest))
}

pub(super) async fn cancel(state: UiState, request: Request) -> Response {
    let acted = match state.acted(request, ControlRole::Operator).await {
        Ok(acted) => acted,
        Err(response) => return response,
    };
    let Some(id) = path_param(&acted.request, "/ui/calls/", "/cancel") else {
        return respond(
            acted.signed,
            fragment(
                StatusCode::NOT_FOUND,
                "bad",
                "Not done",
                "no call has this id",
            ),
        );
    };
    let answer = state
        .ask(
            &acted.signed,
            &acted.via,
            Method::POST,
            &format!("/api/v1/calls/{}:cancel", form::encode(&id)),
            Some(json_body(&[("reason", acted.field("reason"))])),
        )
        .await;
    let result = if answer.is_ok() {
        let body = answer.j();
        let mut result = if body.at("outcome").has("code") {
            let mut done = fragment(
                StatusCode::OK,
                "ok",
                "Cancelled",
                &format!("The call ended {}.", body.at("outcome").s("code")),
            );
            done.1.facts.push(("Call".to_owned(), id.clone()));
            done
        } else {
            let mut asked = fragment(
                StatusCode::OK,
                "ok",
                "Cancel requested",
                "The call was asked to stop and is stopping; the call page shows when it has ended.",
            );
            asked.1.facts.push(("Call".to_owned(), id.clone()));
            asked
        };
        if !body.b("made") {
            result.1.text.push_str(
                " The cancel changed nothing: the call had already ended or been cancelled.",
            );
        }
        result
    } else {
        let mut result = failed(&answer);
        result.1.link = Some((
            "Read the call".to_owned(),
            format!("/ui/calls/{}", form::encode(&id)),
        ));
        result
    };
    respond(acted.signed, result)
}

pub(super) async fn cancel_matching(state: UiState, request: Request) -> Response {
    let acted = match state.acted(request, ControlRole::Operator).await {
        Ok(acted) => acted,
        Err(response) => return response,
    };
    let members = [
        ("op", acted.field("op")),
        ("client_id", acted.field("client_id")),
        ("tenant", acted.field("tenant")),
        ("state", acted.field("state")),
        ("reason", acted.field("reason")),
    ];
    let answer = state
        .ask(
            &acted.signed,
            &acted.via,
            Method::POST,
            "/api/v1/calls:cancel",
            Some(json_body(&members)),
        )
        .await;
    let result = if answer.is_ok() {
        let body = answer.j();
        let cancelled = u64::try_from(body.n("cancelled")).unwrap_or(0);
        let mut done = fragment(
            StatusCode::OK,
            "ok",
            &format!("{} cancelled", count_of(cancelled, "call", "calls")),
            "The calls that matched the filter were cancelled with the reason given.",
        );
        if body.b("more") {
            done.1.tone = "warn";
            "More calls match the filter than one request cancels. Repeat it to cancel the next of them.".clone_into(&mut done.1.text);
            done.1.title = format!(
                "{} cancelled. More calls match",
                count_of(cancelled, "call", "calls")
            );
            done.1.repeat = Some(Repeat {
                action: "/ui/calls/cancel".to_owned(),
                fields: members
                    .iter()
                    .filter(|(name, value)| *name != "reason" && !value.is_empty())
                    .map(|(name, value)| ((*name).to_owned(), value.clone()))
                    .collect(),
                reason: acted.field("reason"),
            });
        }
        done
    } else {
        let mut result = failed(&answer);
        let partial = answer.j().n("cancelled");
        if partial > 0 {
            result.1.text = format!(
                "{} {partial} calls were cancelled before it stopped.",
                result.1.text
            );
        }
        result
    };
    respond(acted.signed, result)
}

pub(super) async fn remove_registration(state: UiState, request: Request) -> Response {
    let acted = match state.acted(request, ControlRole::Operator).await {
        Ok(acted) => acted,
        Err(response) => return response,
    };
    let Some(reg) = path_param(&acted.request, "/ui/registrations/", "/remove") else {
        return respond(
            acted.signed,
            fragment(
                StatusCode::NOT_FOUND,
                "bad",
                "Not done",
                "no registration has this id",
            ),
        );
    };
    let answer = state
        .ask(
            &acted.signed,
            &acted.via,
            Method::DELETE,
            &format!("/api/v1/registrations/{}", form::encode(&reg)),
            None,
        )
        .await;
    let result = if answer.is_ok() {
        let body = answer.j();
        let mut done = fragment(
            StatusCode::OK,
            "ok",
            "Registration removed",
            "The Responder may register again at once; to keep an instance away, disable its client.",
        );
        done.1.facts.push(("Client".to_owned(), body.s("clientId")));
        done.1.facts.push(("Group".to_owned(), body.s("group")));
        done.1.list = body.strings("ops");
        done
    } else {
        failed(&answer)
    };
    respond(acted.signed, result)
}

pub(super) async fn delete_contract(state: UiState, request: Request) -> Response {
    let acted = match state.acted(request, ControlRole::Admin).await {
        Ok(acted) => acted,
        Err(response) => return response,
    };
    let Some(package) = path_param(&acted.request, "/ui/contracts/", "/delete") else {
        return respond(
            acted.signed,
            fragment(
                StatusCode::NOT_FOUND,
                "bad",
                "Not done",
                "no contract has this package",
            ),
        );
    };
    let answer = state
        .ask(
            &acted.signed,
            &acted.via,
            Method::DELETE,
            &format!("/api/v1/contracts/{}", form::encode(&package)),
            None,
        )
        .await;
    let result = if answer.is_ok() {
        let mut done = fragment(
            StatusCode::OK,
            "ok",
            "Contract deleted",
            &format!("{package} was deleted, every revision of it."),
        );
        done.1.link = Some((
            "Back to the contracts".to_owned(),
            "/ui/contracts".to_owned(),
        ));
        done
    } else {
        let mut result = failed(&answer);
        let in_use = answer.j().strings("ops");
        if !in_use.is_empty() {
            result.1.text.push_str(" These ops are in use:");
            result.1.list = in_use;
        }
        result
    };
    respond(acted.signed, result)
}

pub(super) async fn check_contract(state: UiState, request: Request) -> Response {
    let acted = match state
        .acted_within(request, ControlRole::Viewer, BODY_LIMIT)
        .await
    {
        Ok(acted) => acted,
        Err(response) => return response,
    };
    let sent = Sent {
        content_type: acted.content_type.clone(),
        bytes: acted.body.clone(),
    };
    let answer = state
        .ask(
            &acted.signed,
            &acted.via,
            Method::POST,
            "/api/v1/contracts:check",
            Some(sent),
        )
        .await;
    let result = if answer.is_ok() {
        let body = answer.j();
        let mut done = fragment(StatusCode::OK, "ok", "Checked", &body.s("diff_summary"));
        done.1
            .facts
            .push(("Content hash".to_owned(), body.s("content_hash")));
        done.1.list = body
            .list("warnings")
            .iter()
            .map(|warning| {
                format!(
                    "{} {}: {}",
                    warning.s("path"),
                    warning.s("code"),
                    warning.s("message")
                )
            })
            .collect();
        done
    } else {
        let mut result = failed(&answer);
        result.1.list = answer
            .j()
            .list("errors")
            .iter()
            .map(|error| {
                format!(
                    "{} {}: {}",
                    error.s("path"),
                    error.s("code"),
                    error.s("message")
                )
            })
            .collect();
        result
    };
    respond(acted.signed, result)
}

pub(super) async fn reveal(state: UiState, request: Request) -> Response {
    let acted = match state.acted(request, ControlRole::Admin).await {
        Ok(acted) => acted,
        Err(response) => return response,
    };
    let Some(id) = path_param(&acted.request, "/ui/calls/", "/payload") else {
        return respond(
            acted.signed,
            fragment(
                StatusCode::NOT_FOUND,
                "bad",
                "Not done",
                "no call has this id",
            ),
        );
    };
    let part = acted.field("part");
    if part != "request" && part != "result" {
        return respond(
            acted.signed,
            fragment(
                StatusCode::BAD_REQUEST,
                "bad",
                "Not done",
                "the part to reveal is the request or the result",
            ),
        );
    }
    let answer = state
        .get(
            &acted.signed,
            &acted.via,
            &format!("/api/v1/calls/{}/payload?part={part}", form::encode(&id)),
        )
        .await;
    let result = if answer.is_ok() {
        let body = answer.j();
        let mut shown = fragment(
            StatusCode::OK,
            "ok",
            &format!("The {part}"),
            "Shown once: it is not kept by this page, and the reveal is in the audit log.",
        );
        if body.has("errorType") {
            shown
                .1
                .facts
                .push(("Declared error".to_owned(), body.s("errorType")));
        }
        shown.1.payload = Some(body.pretty("payload"));
        shown
    } else {
        failed(&answer)
    };
    respond(acted.signed, result)
}
