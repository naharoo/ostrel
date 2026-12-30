//! The pages of the UI, rendered from templates that hold no script and no style of their own.

use askama::Template;
use axum::http::StatusCode;
use axum::http::header::CONTENT_TYPE;
use axum::response::{IntoResponse, Response};
use ostrel_auth::control::ControlRole;

use super::pager::Pager;
use super::view::J;

/// What every page of a signed-in person shares: who they are, the rail and the token a form sends back.
pub(super) struct Shell {
    pub(super) subject: String,
    pub(super) role: &'static str,
    pub(super) roles: String,
    pub(super) initials: String,
    pub(super) csrf_token: String,
    pub(super) signs_out: bool,
    pub(super) nav: Vec<NavGroup>,
    /// "1 problem", "3 problems"; none where nothing is wrong or the counts could not be read.
    pub(super) problems: Option<String>,
    pub(super) can_operate: bool,
    pub(super) can_admin: bool,
}

pub(super) struct NavGroup {
    title: &'static str,
    items: Vec<NavItem>,
}

struct NavItem {
    href: &'static str,
    label: &'static str,
    icon: &'static str,
    current: bool,
    badge: Option<NavBadge>,
}

struct NavBadge {
    text: String,
    title: String,
}

/// What the rail's badges and the problem pill are told from, which the counts and the ops answer.
///
/// A badge whose read failed is `None`, which is unknown and never zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Badges {
    pub(super) queued: Option<u64>,
    pub(super) invalid_ops: Option<u64>,
    pub(super) groups_out_of_credit: Option<u64>,
}

impl Default for Badges {
    /// The badges of a page that read nothing: none is shown.
    fn default() -> Self {
        Self {
            queued: Some(0),
            invalid_ops: Some(0),
            groups_out_of_credit: Some(0),
        }
    }
}

impl Badges {
    fn problems(self) -> u64 {
        self.invalid_ops.unwrap_or(0) + self.groups_out_of_credit.unwrap_or(0)
    }

    fn unknown(self) -> bool {
        self.queued.is_none() || self.invalid_ops.is_none() || self.groups_out_of_credit.is_none()
    }

    fn pill(self) -> Option<String> {
        let mut parts = Vec::new();
        if self.problems() > 0 {
            parts.push(plural(self.problems(), "problem", "problems"));
        }
        if self.unknown() {
            parts.push("some reads failed".to_owned());
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    }
}

/// The badge of a count: none for zero, `?` and `unknown_title` where the count could not be read.
fn badge(
    number: Option<u64>,
    noun: impl Fn(u64) -> String,
    unknown_title: &str,
) -> Option<NavBadge> {
    match number {
        Some(0) => None,
        Some(number) => Some(NavBadge {
            text: number.to_string(),
            title: noun(number),
        }),
        None => Some(NavBadge {
            text: "?".to_owned(),
            title: unknown_title.to_owned(),
        }),
    }
}

fn plural(count: u64, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

/// The pages that exist, in the groups of the reference's rail, with the page `current` marked.
fn nav(current: &str, badges: Badges) -> Vec<NavGroup> {
    let item = |href, label, icon| NavItem {
        href,
        label,
        icon,
        current: current == href,
        badge: None,
    };
    let with = |mut item: NavItem, badge| {
        item.badge = badge;
        item
    };
    vec![
        NavGroup {
            title: "Traffic",
            items: vec![
                item("/ui/", "Overview", "i-overview"),
                with(
                    item("/ui/calls", "Calls", "i-calls"),
                    badge(
                        badges.queued,
                        |n| format!("{n} calls queued"),
                        "calls queued: unknown, the counts could not be read",
                    ),
                ),
                with(
                    item("/ui/ops", "Ops", "i-ops"),
                    badge(
                        badges.invalid_ops,
                        |n| plural(n, "op INVALID", "ops INVALID"),
                        "ops INVALID: unknown, the ops could not be read",
                    ),
                ),
                with(
                    item("/ui/registrations", "Registrations", "i-regs"),
                    badge(
                        badges.groups_out_of_credit,
                        |n| plural(n, "group out of credit", "groups out of credit"),
                        "groups out of credit: unknown, the counts could not be read",
                    ),
                ),
            ],
        },
        NavGroup {
            title: "Registry",
            items: vec![
                item("/ui/contracts", "Contracts", "i-contracts"),
                item("/ui/dedup", "Dedup lookup", "i-key"),
            ],
        },
        NavGroup {
            title: "Cluster",
            items: vec![
                item("/ui/nodes", "Nodes", "i-nodes"),
                item("/ui/clients", "Clients", "i-clients"),
                item("/ui/config", "Config", "i-config"),
                item("/ui/audit", "Audit log", "i-audit"),
            ],
        },
    ]
}

impl Shell {
    pub(super) fn new(
        subject: &str,
        role: ControlRole,
        csrf_token: String,
        signs_out: bool,
        current: &str,
        badges: Badges,
    ) -> Self {
        let held: Vec<&str> = [
            ControlRole::Viewer,
            ControlRole::Operator,
            ControlRole::Admin,
        ]
        .into_iter()
        .filter(|candidate| role.holds(*candidate))
        .map(ControlRole::name)
        .collect();
        Self {
            subject: subject.to_owned(),
            role: role.name(),
            roles: held.join(", "),
            initials: subject
                .chars()
                .filter(|character| character.is_alphanumeric())
                .take(2)
                .flat_map(char::to_uppercase)
                .collect(),
            csrf_token,
            signs_out,
            nav: nav(current, badges),
            problems: badges.pill(),
            can_operate: role.holds(ControlRole::Operator),
            can_admin: role.holds(ControlRole::Admin),
        }
    }
}

#[derive(Template)]
#[template(path = "ui/signin.html")]
pub(super) struct SignInPage<'a> {
    pub(super) cluster: &'a str,
    pub(super) failure: Option<&'static str>,
    pub(super) login_href: String,
    pub(super) issuer_host: &'a str,
}

#[derive(Template)]
#[template(path = "ui/no_role.html")]
pub(super) struct NoRolePage<'a> {
    pub(super) cluster: &'a str,
    pub(super) subject: &'a str,
}

#[derive(Template)]
#[template(path = "ui/refused.html")]
pub(super) struct RefusedPage<'a> {
    pub(super) cluster: &'a str,
    pub(super) title: &'a str,
    pub(super) message: &'a str,
    pub(super) way_out: &'a str,
    pub(super) way_out_label: &'a str,
}

#[derive(Template)]
#[template(path = "ui/not_found.html")]
pub(super) struct NotFoundPage<'a> {
    pub(super) cluster: &'a str,
    pub(super) shell: Shell,
}

/// A page whose read failed: its title, and the problem the route answered.
#[derive(Template)]
#[template(path = "ui/problem.html")]
pub(super) struct ProblemPage<'a> {
    pub(super) cluster: &'a str,
    pub(super) shell: Shell,
    pub(super) title: &'a str,
    pub(super) status: String,
    pub(super) kind: String,
    pub(super) detail: String,
    pub(super) retry: String,
}

/// A page the person's role does not hold: the reference's forbidden state.
#[derive(Template)]
#[template(path = "ui/forbidden.html")]
pub(super) struct ForbiddenPage<'a> {
    pub(super) cluster: &'a str,
    pub(super) shell: Shell,
    pub(super) title: &'a str,
    pub(super) needs: &'static str,
}

#[derive(Template)]
#[template(path = "ui/overview.html")]
pub(super) struct OverviewPage<'a> {
    pub(super) cluster: &'a str,
    pub(super) shell: Shell,
    pub(super) counts: J,
    pub(super) calls: J,
    /// Which shards did not answer the calls listing, as a phrase, or empty.
    pub(super) calls_incomplete: String,
    pub(super) nodes: J,
    /// Why each read failed, or empty where it answered.
    pub(super) counts_unread: String,
    pub(super) calls_unread: String,
    pub(super) nodes_unread: String,
    pub(super) attention: Vec<Attention>,
    pub(super) groups: Vec<GroupCapacity>,
    pub(super) live: bool,
}

/// One thing the Overview says needs a look.
pub(super) struct Attention {
    pub(super) tone: &'static str,
    pub(super) subject: String,
    pub(super) href: String,
    pub(super) is_op: bool,
    pub(super) text: String,
}

pub(super) struct GroupCapacity {
    pub(super) group: String,
    pub(super) registrations: u64,
    pub(super) free: u64,
    pub(super) queued: u64,
}

pub(super) struct FilterForm {
    pub(super) op: String,
    pub(super) state: String,
    pub(super) tenant: String,
    pub(super) client_id: String,
    pub(super) since: String,
}

#[derive(Template)]
#[template(path = "ui/calls.html")]
pub(super) struct CallsPage<'a> {
    pub(super) cluster: &'a str,
    pub(super) shell: Shell,
    pub(super) data: J,
    /// Which shards did not answer the listing, as a phrase, or empty.
    pub(super) incomplete: String,
    pub(super) filter: FilterForm,
    pub(super) ops: Vec<String>,
    pub(super) pager: Pager,
    pub(super) live: bool,
    pub(super) live_href: String,
    pub(super) bulk_named: bool,
}

#[derive(Template)]
#[template(path = "ui/call.html")]
pub(super) struct CallPage<'a> {
    pub(super) cluster: &'a str,
    pub(super) shell: Shell,
    pub(super) call: J,
    /// `unary`, `broadcast` or `stream`.
    pub(super) kind: &'static str,
    pub(super) live: bool,
    pub(super) live_href: String,
    pub(super) terminal: bool,
}

#[derive(Template)]
#[template(path = "ui/ops.html")]
pub(super) struct OpsPage<'a> {
    pub(super) cluster: &'a str,
    pub(super) shell: Shell,
    pub(super) data: J,
    /// How many ops the cluster has, and in how many contracts, before the filter.
    pub(super) total: usize,
    /// Whether the cluster has more ops than the UI read.
    pub(super) truncated: bool,
    pub(super) contracts: usize,
    pub(super) q: String,
    pub(super) invalid_only: bool,
}

#[derive(Template)]
#[template(path = "ui/op.html")]
pub(super) struct OpPage<'a> {
    pub(super) cluster: &'a str,
    pub(super) shell: Shell,
    pub(super) op: J,
    pub(super) fields: Vec<String>,
    pub(super) limits: Vec<String>,
}

#[derive(Template)]
#[template(path = "ui/registrations.html")]
pub(super) struct RegistrationsPage<'a> {
    pub(super) cluster: &'a str,
    pub(super) shell: Shell,
    pub(super) data: J,
    pub(super) groups: Vec<GroupCapacity>,
    /// Why the counts the groups are made of could not be read, or empty.
    pub(super) groups_unread: String,
    pub(super) pager: Pager,
}

#[derive(Template)]
#[template(path = "ui/contracts.html")]
pub(super) struct ContractsPage<'a> {
    pub(super) cluster: &'a str,
    pub(super) shell: Shell,
    pub(super) data: J,
    pub(super) pager: Pager,
}

#[derive(Template)]
#[template(path = "ui/contract.html")]
pub(super) struct ContractPage<'a> {
    pub(super) cluster: &'a str,
    pub(super) shell: Shell,
    pub(super) contract: J,
    pub(super) revisions: J,
}

#[derive(Template)]
#[template(path = "ui/revision.html")]
pub(super) struct RevisionPage<'a> {
    pub(super) cluster: &'a str,
    pub(super) shell: Shell,
    pub(super) contract: J,
    pub(super) package: String,
    pub(super) package_href: String,
    pub(super) number: String,
    pub(super) previous: Option<u32>,
}

#[derive(Template)]
#[template(path = "ui/diff.html")]
pub(super) struct DiffPage<'a> {
    pub(super) cluster: &'a str,
    pub(super) shell: Shell,
    pub(super) diff: J,
    pub(super) package: String,
    pub(super) package_href: String,
}

#[derive(Template)]
#[template(path = "ui/check.html")]
pub(super) struct CheckPage<'a> {
    pub(super) cluster: &'a str,
    pub(super) shell: Shell,
}

pub(super) struct DedupForm {
    pub(super) op: String,
    pub(super) scope: String,
    pub(super) key: String,
}

#[derive(Template)]
#[template(path = "ui/dedup.html")]
pub(super) struct DedupPage<'a> {
    pub(super) cluster: &'a str,
    pub(super) shell: Shell,
    pub(super) form: DedupForm,
    pub(super) record: Option<J>,
    pub(super) missing: bool,
    pub(super) error: String,
}

#[derive(Template)]
#[template(path = "ui/clients.html")]
pub(super) struct ClientsPage<'a> {
    pub(super) cluster: &'a str,
    pub(super) shell: Shell,
    pub(super) data: J,
    pub(super) pager: Pager,
}

#[derive(Template)]
#[template(path = "ui/nodes.html")]
pub(super) struct NodesPage<'a> {
    pub(super) cluster: &'a str,
    pub(super) shell: Shell,
    pub(super) nodes: J,
    pub(super) listeners: J,
    pub(super) listeners_error: String,
    /// The shards of a sharded Backend; empty for a Backend of one.
    pub(super) shards: J,
    /// Why the shards could not be listed, or empty.
    pub(super) shards_unread: String,
}

#[derive(Template)]
#[template(path = "ui/config.html")]
pub(super) struct ConfigPage<'a> {
    pub(super) cluster: &'a str,
    pub(super) shell: Shell,
    pub(super) hash: String,
    pub(super) text: String,
}

#[derive(Template)]
#[template(path = "ui/audit.html")]
pub(super) struct AuditPage<'a> {
    pub(super) cluster: &'a str,
    pub(super) shell: Shell,
    pub(super) data: J,
    pub(super) action: String,
    pub(super) pager: Pager,
}

/// The answer of an action, shown in place of its dialog's form.
#[derive(Template)]
#[template(path = "ui/action_result.html")]
pub(super) struct ActionResult {
    /// `ok`, `warn` or `bad`.
    pub(super) tone: &'static str,
    pub(super) title: String,
    pub(super) text: String,
    pub(super) facts: Vec<(String, String)>,
    pub(super) list: Vec<String>,
    pub(super) link: Option<(String, String)>,
    pub(super) repeat: Option<Repeat>,
    pub(super) payload: Option<String>,
    /// The role an action needs, where it was refused for want of it.
    pub(super) needs: Option<&'static str>,
}

/// What a repeat of a bulk cancel carries: the filter and the reason it ran with.
pub(super) struct Repeat {
    pub(super) action: String,
    pub(super) fields: Vec<(String, String)>,
    pub(super) reason: String,
}

/// The sentence a template prints after a count.
pub(super) fn count_of(count: u64, one: &str, many: &str) -> String {
    plural(count, one, many)
}

/// `page` as an answer with `status`.
pub(super) fn html(status: StatusCode, page: &impl Template) -> Response {
    match page.render() {
        Ok(text) => (status, [(CONTENT_TYPE, "text/html; charset=utf-8")], text).into_response(),
        Err(error) => {
            tracing::error!(%error, "a page of the UI did not render");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "the page could not be rendered",
            )
                .into_response()
        }
    }
}

/// The sentence the sign-in page gives for a cause it knows, and none for any other: a cause is never echoed.
pub(super) fn failure_text(cause: &str) -> Option<&'static str> {
    match cause {
        "issuer_refused" => Some("The identity provider refused the sign-in."),
        "mismatch" => Some(
            "The response of the identity provider did not match this sign-in, so it was not accepted. Try again.",
        ),
        "session_ended" => Some("Your session ended. Sign in again."),
        "login_expired" => {
            Some("The sign-in took too long, or it was begun in another browser. Try again.")
        }
        "issuer_unavailable" => {
            Some("The identity provider cannot be reached right now. Try again in a moment.")
        }
        _other => None,
    }
}
