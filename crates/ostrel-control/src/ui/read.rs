//! The read pages: each asks the Admin API's routes in process and shows the answer in the shape of its page of
//! the reference. A page a role does not hold is the forbidden state, and a read that fails is shown in place.

use std::collections::BTreeMap;

use axum::extract::Request;
use axum::http::StatusCode;
use axum::response::Response;
use ostrel_auth::control::ControlRole;
use serde_json::Value;

use super::access::{Signed, Turn};
use super::ask::{Answer, Via};
use super::pager::Pager;
use super::pages::{
    Attention, AuditPage, Badges, CallPage, CallsPage, CheckPage, ClientsPage, ConfigPage,
    ContractPage, ContractsPage, DedupForm, DedupPage, DiffPage, FilterForm, ForbiddenPage,
    GroupCapacity, NodesPage, NotFoundPage, OpPage, OpsPage, OverviewPage, ProblemPage,
    RegistrationsPage, RevisionPage, Shell, html,
};
use super::view::J;
use super::{UiState, audit, form};

/// What every page's chrome is told from: the counts and the ops, which feed the rail's badges.
pub(super) struct Chrome {
    pub(super) counts: J,
    pub(super) ops: J,
    /// Why the counts could not be read, or empty where they were.
    pub(super) counts_unread: String,
    pub(super) ops_unread: String,
    pub(super) badges: Badges,
}

/// Why a read failed, or empty where it answered.
fn unread(answer: &Answer) -> String {
    if answer.is_ok() {
        String::new()
    } else {
        answer.detail()
    }
}

impl UiState {
    /// The person of the request, when their role holds `needs`; otherwise the answer to give them.
    pub(super) fn require(
        &self,
        request: &Request,
        needs: ControlRole,
        title: &str,
    ) -> Result<Signed, Response> {
        let signed = match self.identify(request) {
            Ok(signed) => signed,
            Err(turn @ (Turn::Anonymous { .. } | Turn::NoRole { .. })) => {
                return Err(self.turn_away(turn, request));
            }
        };
        if signed.role.holds(needs) {
            return Ok(signed);
        }
        let detail = format!(
            "{} {} needs the `{needs}` role and the session grants `{}`",
            request.method(),
            request.uri().path(),
            signed.role
        );
        audit::denied(
            &self.audit,
            &audit::Actor::of(&self.source, &signed.principal.subject, request),
            &detail,
        );
        let page = ForbiddenPage {
            cluster: &self.cluster,
            shell: self.shell_of(&signed, "", Badges::default()),
            title,
            needs: needs.name(),
        };
        Err(signed.answer(html(StatusCode::FORBIDDEN, &page)))
    }

    pub(super) fn shell_of(&self, signed: &Signed, current: &str, badges: Badges) -> Shell {
        Shell::new(
            &signed.principal.subject,
            signed.role,
            signed.csrf_token.clone(),
            matches!(self.mode, super::Mode::SignIn(_)),
            current,
            badges,
        )
    }

    /// The counts and the ops, once per page, and what the rail's badges make of them.
    pub(super) async fn chrome(&self, signed: &Signed, request: &Via) -> Chrome {
        let counts = self.get(signed, request, "/api/v1/counts").await;
        let ops = self.get_whole(signed, request, "/api/v1/ops").await;
        let (counts_unread, ops_unread) = (unread(&counts), unread(&ops));
        let (counts, ops) = (counts.j(), ops.j());
        let counted = |count: usize| u64::try_from(count).unwrap_or(0);
        let badges = Badges {
            queued: counts_unread
                .is_empty()
                .then(|| u64::try_from(counts.at("totals").n("queueDepth")).unwrap_or(0)),
            invalid_ops: ops_unread
                .is_empty()
                .then(|| counted(ops.list("items").iter().filter(|op| !op.b("valid")).count())),
            groups_out_of_credit: counts_unread.is_empty().then(|| {
                counted(
                    groups_of(&counts)
                        .iter()
                        .filter(|g| g.free == 0 && g.registrations > 0)
                        .count(),
                )
            }),
        };
        Chrome {
            counts,
            ops,
            counts_unread,
            ops_unread,
            badges,
        }
    }

    /// A page whose read failed, in its own shell.
    fn problem(&self, signed: Signed, title: &str, answer: &Answer) -> Response {
        let kind = answer
            .body
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("urn:ostrel:control:unknown")
            .to_owned();
        let retry = if answer.status.is_server_error() {
            "A live page tries again at its next poll; otherwise reload it. Nothing was changed."
                .to_owned()
        } else {
            String::new()
        };
        let page = ProblemPage {
            cluster: &self.cluster,
            shell: self.shell_of(&signed, "", Badges::default()),
            title,
            status: answer.status.to_string(),
            kind,
            detail: answer.detail(),
            retry,
        };
        signed.answer(html(answer.status, &page))
    }
}

/// The groups the counts name, with their registrations, free credits and queue.
pub(super) fn groups_of(counts: &J) -> Vec<GroupCapacity> {
    let mut groups: BTreeMap<String, GroupCapacity> = BTreeMap::new();
    let mut add = |key: &str, apply: &dyn Fn(&mut GroupCapacity, u64)| {
        for entry in counts.list(key) {
            let name = entry.s("group");
            if name == "*" {
                continue;
            }
            let group = groups.entry(name.clone()).or_insert_with(|| GroupCapacity {
                group: name,
                registrations: 0,
                free: 0,
                queued: 0,
            });
            apply(group, u64::try_from(entry.n("count")).unwrap_or(0));
        }
    };
    add("registrations", &|group, n| group.registrations += n);
    add("freeCredits", &|group, n| group.free += n);
    add("queueDepth", &|group, n| group.queued += n);
    groups.into_values().collect()
}

/// The members of the query that `allowed` names and that are not empty, in the order of `allowed`.
fn filters(request: &Request, allowed: &[&str]) -> Vec<(String, String)> {
    let query = form::pairs(request.uri().query().unwrap_or(""));
    allowed
        .iter()
        .filter_map(|name| {
            let value = form::first(&query, name)?;
            (!value.is_empty()).then(|| ((*name).to_owned(), value.to_owned()))
        })
        .collect()
}

/// The value of the member `name` of a list of pairs, or empty.
fn param(pairs: &[(String, String)], name: &str) -> String {
    pairs
        .iter()
        .find(|(candidate, _)| candidate == name)
        .map_or_else(String::new, |(_, value)| value.clone())
}

fn query_pairs(request: &Request) -> Vec<(String, String)> {
    form::pairs(request.uri().query().unwrap_or(""))
}

/// `path` with the filters, the page's cursor and the limit that fits a table.
fn target(path: &str, request: &Request, allowed: &[&str], limit: u32) -> String {
    let mut pairs = filters(request, allowed);
    if let Some(cursor) =
        form::first(&query_pairs(request), "cursor").filter(|cursor| !cursor.is_empty())
    {
        pairs.push(("cursor".to_owned(), cursor.to_owned()));
    }
    pairs.push(("limit".to_owned(), limit.to_string()));
    let query: Vec<String> = pairs
        .iter()
        .map(|(name, value)| format!("{name}={}", form::encode(value)))
        .collect();
    format!("{path}?{}", query.join("&"))
}

fn pager_of(request: &Request, answer: &J, path: &str) -> Pager {
    let next = answer.has("next").then(|| answer.s("next"));
    Pager::of(&query_pairs(request), next.as_deref(), path)
}

/// What the shards that did not answer a calls listing are called in a sentence, or empty when every shard did.
fn unanswered(listing: &J) -> String {
    let shards: Vec<String> = listing
        .numbers("incompleteShards")
        .iter()
        .map(i64::to_string)
        .collect();
    match shards.as_slice() {
        [] => String::new(),
        [one] => format!("shard {one} did not answer"),
        [rest @ .., last] => format!("shards {} and {last} did not answer", rest.join(", ")),
    }
}

/// The path segment after `prefix`, decoded.
fn segment(request: &Request, prefix: &str) -> Option<String> {
    let rest = request.uri().path().strip_prefix(prefix)?;
    let first = rest.split('/').next()?;
    (!first.is_empty()).then(|| form::decode_segment(first))
}

const PAGE_LIMIT: u32 = 50;

/// The entries of Needs attention for the reads that failed and for each shard that did not answer.
fn unread_attention(unread: [(&str, &String); 5], shards: &J) -> Vec<Attention> {
    let mut attention = Vec::new();
    for (subject, why) in unread {
        if !why.is_empty() {
            attention.push(Attention {
                tone: "bad",
                subject: subject.to_owned(),
                href: String::new(),
                is_op: false,
                text: format!("could not be read: {why}"),
            });
        }
    }
    for shard in shards
        .list("items")
        .iter()
        .filter(|s| s.s("health") != "reachable")
    {
        attention.push(Attention {
            tone: "bad",
            subject: format!("Shard {}", shard.n("shard")),
            href: "/ui/nodes".to_owned(),
            is_op: false,
            text: format!(
                "({}) is {}: this node's last probe got no answer",
                shard.s("endpoint"),
                shard.s("health")
            ),
        });
    }
    attention
}

pub(super) async fn overview(state: UiState, request: Request) -> Response {
    let signed = match state.require(&request, ControlRole::Viewer, "Overview") {
        Ok(signed) => signed,
        Err(response) => return response,
    };
    let via = state.via(&request);
    let chrome = state.chrome(&signed, &via).await;
    let calls = state
        .get(
            &signed,
            &via,
            "/api/v1/calls?state=NON_TERMINAL&limit=8&partial=allow",
        )
        .await;
    let nodes = state.get(&signed, &via, "/api/v1/nodes?limit=100").await;
    let shards = state.get(&signed, &via, "/api/v1/shards").await;
    let (calls_unread, nodes_unread, shards_unread) =
        (unread(&calls), unread(&nodes), unread(&shards));
    let (calls, nodes, shards) = (calls.j(), nodes.j(), shards.j());
    let calls_incomplete = unanswered(&calls);
    let groups = groups_of(&chrome.counts);
    let mut attention = unread_attention(
        [
            ("Counts", &chrome.counts_unread),
            ("Ops", &chrome.ops_unread),
            ("Calls", &calls_unread),
            ("Nodes", &nodes_unread),
            ("Shards", &shards_unread),
        ],
        &shards,
    );
    for group in groups.iter().filter(|g| g.free == 0 && g.registrations > 0) {
        attention.push(Attention {
            tone: "bad",
            subject: group.group.clone(),
            href: "/ui/registrations".to_owned(),
            is_op: false,
            text: format!("has no free credits; {} queued", group.queued),
        });
    }
    for op in chrome.ops.list("items").iter().filter(|op| !op.b("valid")) {
        attention.push(Attention {
            tone: "bad",
            subject: op.s("op"),
            href: op.link("/ui/ops/", "op"),
            is_op: true,
            text: "is INVALID: calls to it are refused POLICY_INVALID".to_owned(),
        });
    }
    let mut versions: Vec<String> = nodes
        .list("items")
        .iter()
        .map(|node| node.s("version"))
        .collect();
    versions.sort();
    versions.dedup();
    if versions.len() > 1 {
        attention.push(Attention {
            tone: "warn",
            subject: "Nodes".to_owned(),
            href: "/ui/nodes".to_owned(),
            is_op: false,
            text: format!("run {} versions: {}", versions.len(), versions.join(", ")),
        });
    }
    for node in nodes
        .list("items")
        .iter()
        .filter(|node| node.s("health") == "lapsed")
    {
        attention.push(Attention {
            tone: "warn",
            subject: node.short("nodeId"),
            href: "/ui/nodes".to_owned(),
            is_op: false,
            text: "has lapsed: its lease ended".to_owned(),
        });
    }
    let page = OverviewPage {
        cluster: &state.cluster,
        shell: state.shell_of(&signed, "/ui/", chrome.badges),
        counts: chrome.counts,
        counts_unread: chrome.counts_unread,
        calls,
        calls_unread,
        calls_incomplete,
        nodes,
        nodes_unread,
        attention,
        groups,
        live: true,
    };
    signed.answer(html(StatusCode::OK, &page))
}

/// The microseconds since the epoch a `since` choice of the filter form names, or none for any other value.
fn since_of(choice: &str, now_us: i64) -> Option<i64> {
    let seconds: i64 = match choice {
        "15m" => 15 * 60,
        "1h" => 3_600,
        "24h" => 86_400,
        _other => return None,
    };
    Some(now_us - seconds * 1_000_000)
}

pub(super) async fn calls(state: UiState, request: Request) -> Response {
    let signed = match state.require(&request, ControlRole::Viewer, "Calls") {
        Ok(signed) => signed,
        Err(response) => return response,
    };
    let via = state.via(&request);
    let chrome = state.chrome(&signed, &via).await;
    let named = filters(&request, &["op", "state", "tenant", "client_id", "since"]);
    let mut api = target(
        "/api/v1/calls",
        &request,
        &["op", "state", "tenant", "client_id"],
        PAGE_LIMIT,
    );
    api.push_str("&partial=allow");
    if let Some(since) = named
        .iter()
        .find(|(name, _)| name == "since")
        .and_then(|(_, choice)| since_of(choice, state.now_us()))
    {
        api = format!("{api}&since={since}");
    }
    let answer = state.get(&signed, &via, &api).await;
    if !answer.is_ok() {
        return state.problem(signed, "Calls", &answer);
    }
    let value = |name: &str| param(&named, name);
    let filter = FilterForm {
        op: value("op"),
        state: value("state"),
        tenant: value("tenant"),
        client_id: value("client_id"),
        since: value("since"),
    };
    let live = !matches!(filter.state.as_str(), "COMPLETED");
    let data = answer.j();
    let incomplete = unanswered(&data);
    let live_href = {
        let query = query_pairs(&request);
        let kept: Vec<String> = query
            .iter()
            .map(|(name, value)| format!("{name}={}", form::encode(value)))
            .collect();
        if kept.is_empty() {
            "/ui/calls".to_owned()
        } else {
            format!("/ui/calls?{}", kept.join("&"))
        }
    };
    let page = CallsPage {
        cluster: &state.cluster,
        shell: state.shell_of(&signed, "/ui/calls", chrome.badges),
        pager: pager_of(&request, &data, "/ui/calls"),
        bulk_named: !(filter.op.is_empty()
            && filter.state.is_empty()
            && filter.tenant.is_empty()
            && filter.client_id.is_empty()),
        ops: chrome
            .ops
            .list("items")
            .iter()
            .map(|op| op.s("op"))
            .collect(),
        data,
        incomplete,
        filter,
        live,
        live_href,
    };
    signed.answer(html(StatusCode::OK, &page))
}

pub(super) async fn call(state: UiState, request: Request) -> Response {
    let signed = match state.require(&request, ControlRole::Viewer, "Call") {
        Ok(signed) => signed,
        Err(response) => return response,
    };
    let via = state.via(&request);
    let Some(id) = segment(&request, "/ui/calls/") else {
        return not_found(&state, signed);
    };
    let chrome = state.chrome(&signed, &via).await;
    let answer = state
        .get(
            &signed,
            &via,
            &format!("/api/v1/calls/{}", form::encode(&id)),
        )
        .await;
    if !answer.is_ok() {
        return state.problem(signed, "Call", &answer);
    }
    let call = answer.j();
    let kind = if call.has("collect") {
        "broadcast"
    } else if matches!(
        call.s("exchangePattern").as_str(),
        "CHANNEL" | "REQUEST_STREAM" | "STREAM_REQUEST"
    ) {
        "stream"
    } else {
        "unary"
    };
    let terminal = call.s("state") == "COMPLETED";
    let page = CallPage {
        cluster: &state.cluster,
        shell: state.shell_of(&signed, "/ui/calls", chrome.badges),
        live_href: call.link("/ui/calls/", "callId"),
        live: !terminal,
        terminal,
        kind,
        call,
    };
    signed.answer(html(StatusCode::OK, &page))
}

fn not_found(state: &UiState, signed: Signed) -> Response {
    let page = NotFoundPage {
        cluster: &state.cluster,
        shell: state.shell_of(&signed, "", Badges::default()),
    };
    signed.answer(html(StatusCode::NOT_FOUND, &page))
}

pub(super) async fn ops(state: UiState, request: Request) -> Response {
    let signed = match state.require(&request, ControlRole::Viewer, "Ops") {
        Ok(signed) => signed,
        Err(response) => return response,
    };
    let via = state.via(&request);
    let chrome = state.chrome(&signed, &via).await;
    let answer = state.get_whole(&signed, &via, "/api/v1/ops").await;
    if !answer.is_ok() {
        return state.problem(signed, "Ops", &answer);
    }
    let pairs = query_pairs(&request);
    let q = param(&pairs, "q");
    let invalid_only = param(&pairs, "invalid") == "1";
    let all = answer.j();
    let needle = q.to_lowercase();
    let data = all.keeping_items(|op| {
        (!invalid_only || !op.b("valid"))
            && (needle.is_empty()
                || op.s("op").to_lowercase().contains(&needle)
                || op.s("contract").to_lowercase().contains(&needle))
    });
    let page = OpsPage {
        cluster: &state.cluster,
        shell: state.shell_of(&signed, "/ui/ops", chrome.badges),
        truncated: all.has("next"),
        total: all.list("items").len(),
        contracts: all.distinct_in_items("contract"),
        q,
        invalid_only,
        data,
    };
    signed.answer(html(StatusCode::OK, &page))
}

pub(super) async fn op(state: UiState, request: Request) -> Response {
    let signed = match state.require(&request, ControlRole::Viewer, "Op") {
        Ok(signed) => signed,
        Err(response) => return response,
    };
    let via = state.via(&request);
    let Some(id) = segment(&request, "/ui/ops/") else {
        return not_found(&state, signed);
    };
    let chrome = state.chrome(&signed, &via).await;
    let answer = state
        .get(&signed, &via, &format!("/api/v1/ops/{}", form::encode(&id)))
        .await;
    if !answer.is_ok() {
        return state.problem(signed, "Op", &answer);
    }
    let op = answer.j();
    let page = OpPage {
        cluster: &state.cluster,
        shell: state.shell_of(&signed, "/ui/ops", chrome.badges),
        fields: op.at("policy").keys("fields"),
        limits: op.at("policy").keys("groupMaxInFlight"),
        op,
    };
    signed.answer(html(StatusCode::OK, &page))
}

pub(super) async fn registrations(state: UiState, request: Request) -> Response {
    let signed = match state.require(&request, ControlRole::Viewer, "Registrations") {
        Ok(signed) => signed,
        Err(response) => return response,
    };
    let via = state.via(&request);
    let chrome = state.chrome(&signed, &via).await;
    let answer = state
        .get(
            &signed,
            &via,
            &target("/api/v1/registrations", &request, &[], PAGE_LIMIT),
        )
        .await;
    if !answer.is_ok() {
        return state.problem(signed, "Registrations", &answer);
    }
    let data = answer.j();
    let page = RegistrationsPage {
        cluster: &state.cluster,
        shell: state.shell_of(&signed, "/ui/registrations", chrome.badges),
        groups: groups_of(&chrome.counts),
        groups_unread: chrome.counts_unread,
        pager: pager_of(&request, &data, "/ui/registrations"),
        data,
    };
    signed.answer(html(StatusCode::OK, &page))
}

pub(super) async fn contracts(state: UiState, request: Request) -> Response {
    let signed = match state.require(&request, ControlRole::Viewer, "Contracts") {
        Ok(signed) => signed,
        Err(response) => return response,
    };
    let via = state.via(&request);
    let chrome = state.chrome(&signed, &via).await;
    let answer = state
        .get(
            &signed,
            &via,
            &target("/api/v1/contracts", &request, &[], PAGE_LIMIT),
        )
        .await;
    if !answer.is_ok() {
        return state.problem(signed, "Contracts", &answer);
    }
    let data = answer.j();
    let page = ContractsPage {
        cluster: &state.cluster,
        shell: state.shell_of(&signed, "/ui/contracts", chrome.badges),
        pager: pager_of(&request, &data, "/ui/contracts"),
        data,
    };
    signed.answer(html(StatusCode::OK, &page))
}

pub(super) async fn contract(state: UiState, request: Request) -> Response {
    let signed = match state.require(&request, ControlRole::Viewer, "Contract") {
        Ok(signed) => signed,
        Err(response) => return response,
    };
    let via = state.via(&request);
    let Some(package) = segment(&request, "/ui/contracts/") else {
        return not_found(&state, signed);
    };
    let chrome = state.chrome(&signed, &via).await;
    let detail = state
        .get(
            &signed,
            &via,
            &format!("/api/v1/contracts/{}", form::encode(&package)),
        )
        .await;
    if !detail.is_ok() {
        return state.problem(signed, "Contract", &detail);
    }
    let history = state
        .get(
            &signed,
            &via,
            &format!(
                "/api/v1/contracts/{}/revisions?limit=20",
                form::encode(&package)
            ),
        )
        .await;
    let page = ContractPage {
        cluster: &state.cluster,
        shell: state.shell_of(&signed, "/ui/contracts", chrome.badges),
        contract: detail.j(),
        revisions: history.j(),
    };
    signed.answer(html(StatusCode::OK, &page))
}

pub(super) async fn revision(state: UiState, request: Request) -> Response {
    let signed = match state.require(&request, ControlRole::Viewer, "Revision") {
        Ok(signed) => signed,
        Err(response) => return response,
    };
    let via = state.via(&request);
    let path = request.uri().path().to_owned();
    let parts: Vec<&str> = path
        .trim_start_matches("/ui/contracts/")
        .split('/')
        .collect();
    let [package, "revisions", number] = parts.as_slice() else {
        return not_found(&state, signed);
    };
    let (package, number) = (form::decode_segment(package), form::decode_segment(number));
    let chrome = state.chrome(&signed, &via).await;
    let answer = state
        .get(
            &signed,
            &via,
            &format!(
                "/api/v1/contracts/{}/revisions/{}",
                form::encode(&package),
                form::encode(&number)
            ),
        )
        .await;
    if !answer.is_ok() {
        return state.problem(signed, "Revision", &answer);
    }
    let page = RevisionPage {
        cluster: &state.cluster,
        shell: state.shell_of(&signed, "/ui/contracts", chrome.badges),
        contract: answer.j(),
        package_href: form::encode(&package),
        previous: number.parse::<u32>().ok().filter(|n| *n > 1).map(|n| n - 1),
        package,
        number,
    };
    signed.answer(html(StatusCode::OK, &page))
}

pub(super) async fn diff(state: UiState, request: Request) -> Response {
    let signed = match state.require(&request, ControlRole::Viewer, "Diff") {
        Ok(signed) => signed,
        Err(response) => return response,
    };
    let via = state.via(&request);
    let Some(package) = segment(&request, "/ui/contracts/") else {
        return not_found(&state, signed);
    };
    let query = query_pairs(&request);
    let (Some(from), Some(to)) = (form::first(&query, "from"), form::first(&query, "to")) else {
        return not_found(&state, signed);
    };
    let chrome = state.chrome(&signed, &via).await;
    let answer = state
        .get(
            &signed,
            &via,
            &format!(
                "/api/v1/contracts/{}/revisions/{}/diff?against={}",
                form::encode(&package),
                form::encode(to),
                form::encode(from)
            ),
        )
        .await;
    if !answer.is_ok() {
        return state.problem(signed, "Diff", &answer);
    }
    let page = DiffPage {
        cluster: &state.cluster,
        shell: state.shell_of(&signed, "/ui/contracts", chrome.badges),
        diff: answer.j(),
        package_href: form::encode(&package),
        package,
    };
    signed.answer(html(StatusCode::OK, &page))
}

pub(super) async fn check(state: UiState, request: Request) -> Response {
    let signed = match state.require(&request, ControlRole::Viewer, "Check a contract") {
        Ok(signed) => signed,
        Err(response) => return response,
    };
    let via = state.via(&request);
    let chrome = state.chrome(&signed, &via).await;
    let page = CheckPage {
        cluster: &state.cluster,
        shell: state.shell_of(&signed, "/ui/contracts", chrome.badges),
    };
    signed.answer(html(StatusCode::OK, &page))
}

pub(super) async fn dedup(state: UiState, request: Request) -> Response {
    let signed = match state.require(&request, ControlRole::Operator, "Dedup lookup") {
        Ok(signed) => signed,
        Err(response) => return response,
    };
    let via = state.via(&request);
    let chrome = state.chrome(&signed, &via).await;
    let named = filters(&request, &["op", "scope", "key"]);
    let value = |name: &str| param(&named, name);
    let form_values = DedupForm {
        op: value("op"),
        scope: value("scope"),
        key: value("key"),
    };
    let searched = named.len() == 3;
    let (mut record, mut missing, mut error) = (None, false, String::new());
    if searched {
        let query: Vec<String> = named
            .iter()
            .map(|(name, value)| format!("{name}={}", form::encode(value)))
            .collect();
        let answer = state
            .get(&signed, &via, &format!("/api/v1/dedup?{}", query.join("&")))
            .await;
        if answer.is_ok() {
            record = Some(answer.j());
        } else if answer.status == StatusCode::NOT_FOUND {
            missing = true;
        } else {
            error = answer.detail();
        }
    }
    let page = DedupPage {
        cluster: &state.cluster,
        shell: state.shell_of(&signed, "/ui/dedup", chrome.badges),
        form: form_values,
        record,
        missing,
        error,
    };
    signed.answer(html(StatusCode::OK, &page))
}

pub(super) async fn clients(state: UiState, request: Request) -> Response {
    let signed = match state.require(&request, ControlRole::Viewer, "Clients") {
        Ok(signed) => signed,
        Err(response) => return response,
    };
    let via = state.via(&request);
    let chrome = state.chrome(&signed, &via).await;
    let answer = state
        .get(
            &signed,
            &via,
            &target("/api/v1/clients", &request, &[], PAGE_LIMIT),
        )
        .await;
    if !answer.is_ok() {
        return state.problem(signed, "Clients", &answer);
    }
    let data = answer.j();
    let page = ClientsPage {
        cluster: &state.cluster,
        shell: state.shell_of(&signed, "/ui/clients", chrome.badges),
        pager: pager_of(&request, &data, "/ui/clients"),
        data,
    };
    signed.answer(html(StatusCode::OK, &page))
}

pub(super) async fn nodes(state: UiState, request: Request) -> Response {
    let signed = match state.require(&request, ControlRole::Viewer, "Nodes") {
        Ok(signed) => signed,
        Err(response) => return response,
    };
    let via = state.via(&request);
    let chrome = state.chrome(&signed, &via).await;
    let nodes = state.get_whole(&signed, &via, "/api/v1/nodes").await;
    if !nodes.is_ok() {
        return state.problem(signed, "Nodes", &nodes);
    }
    let listeners = state.get_whole(&signed, &via, "/api/v1/listeners").await;
    let shards = state.get(&signed, &via, "/api/v1/shards").await;
    let page = NodesPage {
        shards_unread: unread(&shards),
        shards: shards.j(),
        cluster: &state.cluster,
        shell: state.shell_of(&signed, "/ui/nodes", chrome.badges),
        nodes: nodes.j(),
        listeners_error: if listeners.is_ok() {
            String::new()
        } else {
            listeners.detail()
        },
        listeners: listeners.j(),
    };
    signed.answer(html(StatusCode::OK, &page))
}

pub(super) async fn config(state: UiState, request: Request) -> Response {
    let signed = match state.require(&request, ControlRole::Admin, "Config") {
        Ok(signed) => signed,
        Err(response) => return response,
    };
    let via = state.via(&request);
    let chrome = state.chrome(&signed, &via).await;
    let answer = state.get(&signed, &via, "/api/v1/config").await;
    if !answer.is_ok() {
        return state.problem(signed, "Config", &answer);
    }
    let document = answer.j();
    let page = ConfigPage {
        cluster: &state.cluster,
        shell: state.shell_of(&signed, "/ui/config", chrome.badges),
        hash: document.s("hash"),
        text: document.pretty("config"),
    };
    signed.answer(html(StatusCode::OK, &page))
}

pub(super) async fn audit(state: UiState, request: Request) -> Response {
    let signed = match state.require(&request, ControlRole::Admin, "Audit log") {
        Ok(signed) => signed,
        Err(response) => return response,
    };
    let via = state.via(&request);
    let chrome = state.chrome(&signed, &via).await;
    let answer = state
        .get(
            &signed,
            &via,
            &target("/api/v1/audit", &request, &["action"], PAGE_LIMIT),
        )
        .await;
    if !answer.is_ok() {
        return state.problem(signed, "Audit log", &answer);
    }
    let data = answer.j();
    let page = AuditPage {
        cluster: &state.cluster,
        shell: state.shell_of(&signed, "/ui/audit", chrome.badges),
        action: param(&filters(&request, &["action"]), "action"),
        pager: pager_of(&request, &data, "/ui/audit"),
        data,
    };
    signed.answer(html(StatusCode::OK, &page))
}
