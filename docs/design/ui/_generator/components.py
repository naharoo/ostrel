"""Page bodies shared by the five prototypes.

Every builder takes the prototype `p` (see protos.py) and returns HTML. The markup uses one neutral
class vocabulary (panel, tbl, badge, kv, timeline, callout, ...) that each prototype's stylesheet
gives its own character; `p` decides the composition where the prototypes differ.
"""

from html import escape as e

import data as D

ROLE_LEVEL = {"viewer": 0, "operator": 1, "admin": 2}


# ---------- small helpers ----------

def ago(s):
    s = float(s)
    if s < 0:
        return "in " + dur(-s)
    if s < 1:
        return "just now"
    if s < 60:
        return f"{s:.0f} s ago" if s >= 10 or s == int(s) else f"{s:.1f} s ago"
    if s < 3600:
        return f"{s // 60:.0f} min ago"
    if s < 86400:
        return f"{s // 3600:.0f} h ago"
    if s < 2 * 86400:
        return "yesterday"
    return f"{s // 86400:.0f} d ago"


def dur(s):
    s = float(s)
    if s < 60:
        return f"{s:.0f} s" if s == int(s) else f"{s:.1f} s"
    if s < 3600:
        return f"{s // 60:.0f} min {s % 60:.0f} s" if s % 60 else f"{s // 60:.0f} min"
    if s < 86400:
        return f"{s // 3600:.0f} h {s % 3600 // 60:.0f} min"
    return f"{s // 86400:.0f} d {s % 86400 // 3600:.0f} h"


def t(seconds_ago, text=None):
    when = D.at(seconds_ago)
    iso = when.strftime("%Y-%m-%dT%H:%M:%S.%f")[:-3] + "Z"
    title = when.strftime("%Y-%m-%d %H:%M:%S UTC")
    return f'<time datetime="{iso}" title="{title}">{e(text or ago(seconds_ago))}</time>'


def icon(name, label=None):
    if label:
        return f'<svg class="ico" role="img" aria-label="{e(label)}"><use href="#i-{name}"/></svg>'
    return f'<svg class="ico" aria-hidden="true"><use href="#i-{name}"/></svg>'


def short_id(full):
    if full.startswith("sha256:"):
        return full[:15] + "…"
    if "_" in full[:3]:
        prefix, rest = full.split("_", 1)
        return f"{prefix}_…{rest[-6:]}"
    return full if len(full) <= 16 else f"{full[:8]}…{full[-4:]}"


def ident(full, p, link=None):
    text = full if not p.short_ids else short_id(full)
    inner = f'<span class="id mono" title="{e(full)}">{e(text)}</span>'
    if p.short_ids and text != full:
        inner = f'<span class="id mono" title="{e(full)}"><span class="visually-hidden">{e(full)}</span><span aria-hidden="true">{e(text)}</span></span>'
    if link:
        inner = f'<a href="{link}">{inner}</a>'
    if p.copy_buttons:
        inner = f'<span class="id-wrap">{inner}<button type="button" class="copy" data-copy="{e(full)}" aria-label="Copy {e(full)}">{icon("copy")}</button></span>'
    return inner


def full_ident(full, p):
    inner = f'<span class="id mono">{e(full)}</span>'
    if p.copy_buttons:
        inner = f'<span class="id-wrap">{inner}<button type="button" class="copy" data-copy="{e(full)}" aria-label="Copy {e(full)}">{icon("copy")}</button></span>'
    return inner


def op_name(op, link=None):
    pkg, rest = op.rsplit(".", 1)
    inner = f'<span class="op mono"><span class="op-pkg">{e(pkg)}.</span><wbr><span class="op-svc">{e(rest)}</span></span>'
    return f'<a href="{link}">{inner}</a>' if link else inner


def op_link(op):
    return "op.html" if op == "acme.billing.v1.Invoices/Issue" else "ops.html"


def mono(text):
    return f'<code class="mono">{e(str(text))}</code>'


def num(n):
    return f"{n:,}".replace(",", " ") if isinstance(n, int) and n >= 10000 else str(n)


STATE_GLYPH = {"ADMITTED": "dot", "WAITING": "clock", "QUEUED": "queue", "RUNNING": "play", "BACKOFF": "pause",
               "COMPLETED": "stop", "NON_TERMINAL": "dot"}


def state_badge(state):
    return f'<span class="badge st st-{state.lower()}">{icon(STATE_GLYPH.get(state, "dot"))}{e(state)}</span>'


OUTCOME_KIND = {"OK": "ok", "APP_ERROR": "bad", "OVERLOADED": "warn", "NO_RESPONDERS": "warn", "THROTTLED": "warn",
                "CANCELLED": "neutral", "DEADLINE_EXCEEDED": "bad", "RESPONDER_LOST": "bad", "RESPONDER_FAILED": "bad",
                "INCOMPLETE": "warn", "INTERNAL": "bad"}
KIND_ICON = {"ok": "check", "bad": "x", "warn": "alert", "neutral": "minus", "info": "info"}


def outcome_badge(code, extra=None):
    kind = OUTCOME_KIND.get(code, "neutral")
    x = f'<span class="badge-extra">{e(extra)}</span>' if extra else ""
    return f'<span class="badge oc oc-{kind}">{icon(KIND_ICON[kind])}{e(code)}</span>{x}'


def health_badge(h):
    kind = "ok" if h == "alive" else "bad"
    return f'<span class="badge oc oc-{kind}">{icon(KIND_ICON[kind])}{e(h)}</span>'


def layer_badge(source):
    label = {"builtin": "builtin", "cluster": "cluster", "service": "service", "op": "op", "group_override": "group_override"}[source]
    return f'<span class="badge ly ly-{source}" title="{e(dict((k, d) for k, _, d in D.LAYERS)[source])}"><span class="ly-mark" aria-hidden="true"></span>{e(label)}</span>'


def pills(labels):
    return '<span class="pills">' + "".join(
        f'<span class="pill"><span class="pill-k">{e(k)}</span><span class="pill-v">{e(v)}</span></span>' for k, v in labels.items()) + "</span>"


def tags(items):
    return '<span class="tags">' + "".join(f'<span class="tag">{e(i)}</span>' for i in items) + "</span>"


def yesno(v, yes="yes", no="no"):
    return (f'<span class="yn yn-yes">{icon("check")}{yes}</span>' if v else f'<span class="yn yn-no">{icon("minus")}{no}</span>')


def bar(value, total, label=None, kind=None):
    pct = 0 if total == 0 else round(100 * value / total)
    kind = kind or ("bad" if value == 0 and total else "warn" if pct < 15 else "ok")
    text = label if label is not None else f"{value} of {total} free"
    return (f'<span class="bar bar-{kind}"><span class="bar-track" aria-hidden="true"><span class="bar-fill" style="--v:{pct}%"></span></span>'
            f'<span class="bar-text">{e(text)}</span></span>')


def spark(series, cls="", w=120, h=32, area=True, label=None):
    lo, hi = min(series), max(series)
    span = (hi - lo) or 1
    pts = []
    for i, v in enumerate(series):
        x = round(i * (w - 2) / (len(series) - 1) + 1, 1)
        y = round(h - 3 - (v - lo) * (h - 6) / span, 1)
        pts.append((x, y))
    line = " ".join(f"{x},{y}" for x, y in pts)
    poly = f'<polygon class="spark-area" points="1,{h} {line} {w - 1},{h}"/>' if area else ""
    lx, ly = pts[-1]
    aria = f'role="img" aria-label="{e(label)}"' if label else 'aria-hidden="true"'
    return (f'<svg class="spark {cls}" viewBox="0 0 {w} {h}" preserveAspectRatio="none" {aria}>{poly}'
            f'<polyline class="spark-line" points="{line}"/><circle class="spark-dot" cx="{lx}" cy="{ly}" r="2.2"/></svg>')


def series_label(name, series, unit=""):
    return f"{name}, last minute: from {series[0]}{unit} to {series[-1]}{unit}"


def table(caption, cols, rows, cls="", caption_visible=False, row_cls=None):
    """cols: list of (label, cls). rows: list of cell lists; the first cell is the row header."""
    head = "".join(f'<th scope="col" class="{c}">{l}</th>' for l, c in cols)
    body = []
    for ri, r in enumerate(rows):
        cells = []
        for i, (cell, (label, c)) in enumerate(zip(r, cols)):
            plain = label.split("<")[0].strip() or "Actions"
            if i == 0:
                cells.append(f'<th scope="row" class="{c}">{cell}</th>')
            else:
                cells.append(f'<td class="{c}" data-label="{e(plain)}">{cell}</td>')
        rc = f' class="{row_cls[ri]}"' if row_cls and row_cls[ri] else ""
        body.append(f"<tr{rc}>{''.join(cells)}</tr>")
    cap_cls = "" if caption_visible else ' class="visually-hidden"'
    cid = "t-" + "".join(ch for ch in caption.lower() if ch.isalnum())[:24]
    return (f'<div class="tbl-wrap" role="region" aria-labelledby="{cid}" tabindex="0">'
            f'<table class="tbl {cls}"><caption id="{cid}"{cap_cls}>{e(caption)}</caption>'
            f'<thead><tr>{head}</tr></thead><tbody>{"".join(body)}</tbody></table></div>')


def kv(pairs, cls=""):
    return f'<dl class="kv {cls}">' + "".join(f'<div class="kv-row"><dt>{k}</dt><dd>{v}</dd></div>' for k, v in pairs) + "</dl>"


def panel(title, body, pid=None, actions="", sub="", cls="", level=2):
    hid = pid or ("p-" + "".join(ch for ch in title.lower() if ch.isalnum())[:24])
    s = f'<p class="panel-sub">{sub}</p>' if sub else ""
    a = f'<div class="panel-actions">{actions}</div>' if actions else ""
    return (f'<section class="panel {cls}" aria-labelledby="{hid}"><header class="panel-head"><div class="panel-titles">'
            f'<h{level} id="{hid}">{title}</h{level}>{s}</div>{a}</header><div class="panel-body">{body}</div></section>')


def callout(kind, title, body, href=None, link_text=None):
    link = f' <a class="callout-link" href="{href}">{link_text}</a>' if href else ""
    word = {"bad": "Problem", "warn": "Warning", "info": "Note", "ok": "OK"}[kind]
    return (f'<div class="callout callout-{kind}">{icon(KIND_ICON[kind])}<div class="callout-text">'
            f'<p class="callout-title"><span class="visually-hidden">{word}: </span>{title}</p><p>{body}{link}</p></div></div>')


def gate(level, button_html, note=None):
    note = note or f"Needs the {level} role"
    return (f'<span class="gate" data-needs="{level}">{button_html}'
            f'<span class="role-note" hidden>{icon("lock")}{e(note)}</span></span>')


def btn(label, cls="", ic=None, attrs=""):
    i = icon(ic) if ic else ""
    return f'<button type="button" class="btn {cls}" {attrs}>{i}<span>{label}</span></button>'


def link_btn(label, href, cls="", ic=None):
    i = icon(ic) if ic else ""
    return f'<a class="btn {cls}" href="{href}">{i}<span>{label}</span></a>'


def live_bar(p, what="Live"):
    return (f'<div class="live" data-live><span class="live-dot" aria-hidden="true"></span>'
            f'<span class="live-text"><span class="live-label">{what}</span> · updated <span data-live-age>2 s</span> ago</span>'
            f'<button type="button" class="btn btn-ghost btn-sm" data-live-toggle aria-pressed="false">{icon("pause")}<span>Pause</span></button></div>')


def page_gate(level, body):
    return (f'<div data-page-needs="{level}"><div class="gate-allowed">{body}</div>'
            f'<div class="gate-denied" hidden>{forbidden(level)}</div></div>')


def forbidden(level):
    return (f'<div class="problem problem-forbidden">{icon("lock")}<div><h2>This page needs the {level} role</h2>'
            f'<p>You are signed in as <strong>{e(D.USER["subject"])}</strong> with the role <strong data-role-name>operator</strong>. '
            f'The Admin API answered <code class="mono">403</code> and recorded the refusal in the audit log as <code class="mono">control.denied</code>.</p>'
            f'<p>Ask an admin of <strong>{D.CLUSTER}</strong> for access, or, in this prototype, '
            f'<button type="button" class="btn btn-sm" data-set-role="admin">preview as admin</button></p></div></div>')


def kpi(label, value, series=None, note="", kind="", href=None, unit=""):
    sp = spark(series, label=series_label(label, series, unit)) if series else ""
    inner = (f'<span class="stat-label">{e(label)}</span><span class="stat-value">{value}<span class="stat-unit">{e(unit)}</span></span>'
             f'{sp}<span class="stat-note">{note}</span>')
    tag = f'<a class="stat stat-{kind}" href="{href}">' if href else f'<div class="stat stat-{kind}">'
    return tag + inner + ("</a>" if href else "</div>")


# ---------- shared fragments ----------

def attention_items(p):
    return [
        ("bad", "Group <strong>invoicing-eu</strong> has no free credits",
         "All 4 registrations report 0 advertised credits and 48 of 48 places are taken. 37 calls to "
         f"{op_name('acme.billing.v1.Invoices/Issue')} are queued and the queue has grown for a minute; one call already ended "
         "<code class=\"mono\">OVERLOADED</code>.", "registrations.html", "See the group"),
        ("warn", "1 op is <strong>INVALID</strong>",
         f"{op_name('acme.legacy.v1.Ledger/Post')} breaks <code class=\"mono\">ALO_REQUIRES_UNARY</code> under the current config; its calls are rejected <code class=\"mono\">POLICY_INVALID</code>.",
         "ops.html", "See the op"),
        ("info", "Rolling upgrade half done",
         "<span class=\"mono\">ostrel-2</span> runs 1.4.1; the other two nodes run 1.4.2.", "nodes.html", "See the nodes"),
    ]


def attention_list(p):
    return '<div class="callouts">' + "".join(callout(k, ti, b, h, l) for k, ti, b, h, l in attention_items(p)) + "</div>"


def nodes_table(p, compact=False):
    rows = []
    for n in D.NODES:
        rows.append([
            f'<span class="mono strong">{n["name"]}</span><span class="cell-sub">{ident(n["nodeId"], p)}</span>',
            health_badge(n["health"]),
            f'<span class="mono">{n["version"]}</span>' + (' <span class="tag tag-warn">previous</span>' if n["version"] != "1.4.2" else ""),
            f'<span class="num">{n["connections"]}</span>', f'<span class="num">{n["sessions"]}</span>',
            spark(n["calls"], label=series_label("Calls per second on " + n["name"], n["calls"], "/s"), w=80, h=20),
            t(n["started"], "up " + dur(n["started"]).split(" ")[0] + " " + dur(n["started"]).split(" ")[1]),
        ])
    cols = [("Node", ""), ("Health", ""), ("Version", ""), ("Connections", "num"), ("Sessions", "num"), ("Calls / s", "spark-cell"), ("Started", "")]
    return table("Nodes of the cluster", cols, rows, "tbl-nodes")


def calls_rows(p, calls=None):
    rows = []
    for c in calls or D.CALLS:
        oc = c["outcome"]
        if oc:
            code, executed, attempts, extra = oc
            ocell = outcome_badge(code, extra) + f'<span class="cell-sub">{attempts} attempt{"s" if attempts > 1 else ""} · executed {executed}</span>'
        else:
            ocell = '<span class="muted">in progress</span>'
        dl = c["deadlineIn"]
        deadline = t(-dl, "in " + dur(dl)) if dl > 0 else t(-dl, dur(-dl) + " ago")
        rows.append([
            ident(c["callId"], p, c["href"] or None) if c["href"] else ident(c["callId"], p),
            op_name(c["op"], op_link(c["op"])), state_badge(c["state"]), ocell,
            f'<span class="mono">{e(c["tenant"])}</span>', f'<span class="mono">{e(c["clientId"])}</span>',
            t(c["admitted"]), deadline,
        ])
    return rows


CALL_COLS = [("Call", ""), ("Op", ""), ("State", ""), ("Outcome", ""), ("Tenant", ""), ("Client", ""), ("Admitted", ""), ("Deadline", "")]


def recent_calls(p, n=6):
    return table("Recent calls", CALL_COLS[:4] + [CALL_COLS[6]], [r[:4] + [r[6]] for r in calls_rows(p)[:n]], "tbl-calls")


def ops_glance(p):
    rows = []
    for o in D.OPS:
        if o["liveRegistrations"] == 0 and o["valid"]:
            continue
        rows.append([op_name(o["op"], op_link(o["op"])),
                     f'<span class="num">{o["inFlight"]}</span>',
                     f'<span class="num{" num-bad" if o["queued"] > 10 else ""}">{o["queued"]}</span>',
                     f'<span class="num">{o["credits"]}</span>' if o["valid"] else '<span class="badge oc oc-warn">' + icon("alert") + 'INVALID</span>',
                     f'<span class="num">{o["liveRegistrations"]}</span>'])
    rows.sort(key=lambda r: 0 if ">37<" in r[2] else 1)
    return table("Ops at a glance", [("Op", ""), ("In flight", "num"), ("Queued", "num"), ("Free credits", "num"), ("Registrations", "num")], rows, "tbl-ops")


# ---------- dialogs ----------

def cancel_dialog(call_id):
    return f'''<dialog id="dlg-cancel" class="dlg" aria-labelledby="dlg-cancel-title" closedby="any" data-result="Cancel requested. Attempt 2 is stopping; the call ends CANCELLED once its Handler stops or its lease runs out.">
<form method="dialog" class="dlg-form">
<h1 id="dlg-cancel-title" class="dlg-title">Cancel this call?</h1>
<p class="dlg-text">Ostrel stops attempt 2 on <span class="mono">orders-svc-84c1f-e5h1q</span> and ends the call <code class="mono">CANCELLED</code>. The Handler may already have changed state: the call will report <code class="mono">executed: UNKNOWN</code>.</p>
<p class="dlg-meta mono">{e(call_id)}</p>
<label class="field"><span class="field-label">Reason <span class="field-hint">recorded in the audit log and on the attempt · at most 256 characters</span></span>
<textarea name="reason" rows="3" maxlength="256" required data-counter="reason-count" placeholder="e.g. duplicate order reported by the customer"></textarea></label>
<p class="field-count" id="reason-count" aria-live="polite">0 / 256</p>
<div class="dlg-actions"><button class="btn" value="keep" formnovalidate autofocus>Keep running</button><button class="btn btn-danger" value="confirm">{icon("stop")}<span>Cancel call</span></button></div>
</form></dialog>'''


def bulk_dialog():
    return f'''<dialog id="dlg-bulk" class="dlg" aria-labelledby="dlg-bulk-title" closedby="any" data-result="212 calls cancelled. None of the listing is left (more: false).">
<form method="dialog" class="dlg-form">
<h1 id="dlg-bulk-title" class="dlg-title">Cancel every call that matches?</h1>
<p class="dlg-text">The filter is <code class="mono">op=acme.billing.v1.Invoices/Issue</code>, <code class="mono">state=NON_TERMINAL</code>. Ostrel cancels at most 1,000 per request and says when calls remain; calls admitted meanwhile are not cancelled.</p>
<label class="field"><span class="field-label">Reason <span class="field-hint">at most 256 characters</span></span>
<textarea name="reason" rows="3" maxlength="256" required data-counter="bulk-count"></textarea></label>
<p class="field-count" id="bulk-count" aria-live="polite">0 / 256</p>
<div class="dlg-actions"><button class="btn" value="keep" formnovalidate autofocus>Keep them</button><button class="btn btn-danger" value="confirm">Cancel matching calls</button></div>
</form></dialog>'''


def remove_dialog():
    return f'''<dialog id="dlg-remove" class="dlg" aria-labelledby="dlg-remove-title" closedby="any" data-result="Registration removed. Its Session learns at its next heartbeat and may register again.">
<form method="dialog" class="dlg-form">
<h1 id="dlg-remove-title" class="dlg-title">Remove this registration?</h1>
<p class="dlg-text">No new attempt is claimed under <span class="mono" data-fill="reg">the registration</span>. Attempts already running continue under their own leases and their results are accepted. The removal bars nothing: the Session may register again.</p>
<div class="dlg-actions"><button class="btn" value="keep" autofocus>Keep it</button><button class="btn btn-danger" value="confirm">{icon("trash")}<span>Remove registration</span></button></div>
</form></dialog>'''


def delete_contract_dialog():
    return f'''<dialog id="dlg-delete" class="dlg" aria-labelledby="dlg-delete-title" closedby="any" data-result="Refused (409): acme.billing.v1.Invoices/Issue and 3 more ops have live registrations.">
<form method="dialog" class="dlg-form">
<h1 id="dlg-delete-title" class="dlg-title">Delete acme.billing.v1?</h1>
<p class="dlg-text">Ostrel refuses while any op of the contract has a live registration or a call in progress. Right now all 4 ops have registrations, so this delete will be refused and recorded.</p>
<div class="dlg-actions"><button class="btn" value="keep" autofocus>Keep the contract</button><button class="btn btn-danger" value="confirm">{icon("trash")}<span>Delete contract</span></button></div>
</form></dialog>'''


def toast():
    return '<div class="toast" role="status" aria-live="polite" hidden></div>'


# ---------- pages ----------

def page_calls(p, empty=False):
    states = ["", "ADMITTED", "WAITING", "QUEUED", "RUNNING", "BACKOFF", "COMPLETED", "NON_TERMINAL"]
    opt = "".join(f'<option value="{s}"{" selected" if s == "" else ""}>{s or "Any state"}</option>' for s in states)
    ops = "".join(f'<option>{e(o["op"])}</option>' for o in D.OPS)
    tenant = "acme-latam" if empty else ""
    filters = f'''<form class="filters" action="{"calls-empty.html" if not empty else "calls.html"}" role="search" aria-label="Filter calls">
<label class="field field-inline"><span class="field-label">Op</span><select name="op"><option value="">Any op</option>{ops}</select></label>
<label class="field field-inline"><span class="field-label">State</span><select name="state">{opt}</select></label>
<label class="field field-inline"><span class="field-label">Tenant</span><input name="tenant" value="{tenant}" placeholder="any" data-slash-focus></label>
<label class="field field-inline"><span class="field-label">Client</span><input name="client_id" placeholder="any"></label>
<label class="field field-inline"><span class="field-label">Since</span><select name="since"><option>15 min</option><option selected>1 h</option><option>24 h</option></select></label>
<button class="btn btn-primary" type="submit">{icon("filter")}<span>Apply</span></button>
{'<a class="btn btn-ghost" href="calls.html">Clear</a>' if empty else ''}
</form>'''
    actions = gate("operator", btn("Cancel matching…", "btn-danger-ghost", "stop", 'command="show-modal" commandfor="dlg-bulk"'))
    if empty:
        body = (f'<div class="empty">{icon("search")}<h2>No calls match these filters</h2>'
                f'<p>No call of tenant <code class="mono">acme-latam</code> was admitted in the last hour. Calls stay listed until their result retention ends (15 min by default).</p>'
                f'<p><a class="btn" href="calls.html">Clear the filters</a></p></div>')
    else:
        body = table("Calls", CALL_COLS, calls_rows(p), "tbl-calls") + \
            '<nav class="pager" aria-label="Pages"><span>14 calls on this page</span><a class="btn btn-ghost btn-sm" href="calls.html" aria-disabled="true">Previous</a><a class="btn btn-sm" href="calls.html">Next page</a></nav>'
    kpis = p.kpis([kpi("Running", "3", None, "of 14 listed"), kpi("Queued", "37", D.GAUGES["queue"]["series"], "invoicing-eu", "bad"),
                   kpi("Failed last hour", "23", D.GAUGES["errors"]["series"], "OVERLOADED mostly", "warn")])
    explain = p.explain("A call is one request by a caller. It stays here while it runs and for its result retention after; payloads never appear in this list.")
    return p.page_head("Calls", "Filter by op, state, tenant or client. Updates every 2 s.", actions + live_bar(p)) + explain + kpis + \
        panel("Filter", filters, cls="panel-filters", level=2) + body + bulk_dialog() + toast()


def timeline_svg(call, total_from, total_to):
    """Attempts on a time axis from admission to the deadline (or the end). Times are seconds ago; negative is in the future."""
    span = total_from - total_to
    def pct(s): return round((total_from - s) / span * 100, 2)
    rows = []
    for a in call["attempts"]:
        end = a["end"] if a["end"] is not None else 0
        kind = "live" if a["outcome"] is None else OUTCOME_KIND.get(a["outcome"], "neutral")
        rows.append(f'<div class="tl-row"><span class="tl-bar tl-{kind}" style="--l:{pct(a["start"])}%;--w:{max(1.2, pct(end) - pct(a["start"]))}%">#{a["n"]}</span></div>')
    now = f'<span class="tl-now" style="--l:{pct(0)}%"></span>' if total_to < 0 else ""
    ticks = ('<div class="tl-ticks" aria-hidden="true"><span>admitted</span>'
             + (f'<span class="tl-tick-now" style="--l:{pct(0)}%">now</span>' if total_to < 0 else "")
             + f'<span>{"deadline" if total_to < 0 else "ended"}</span></div>')
    return (f'<div class="tl" role="img" aria-label="Attempts on a time axis from admission to the {"deadline" if total_to < 0 else "end"}; the list below says the same">'
            f'<div class="tl-rows">{"".join(rows)}{now}</div>{ticks}</div>')


def attempts_list(p, call, base):
    items = []
    for a in call["attempts"]:
        if a["outcome"] is None:
            kind, status = "live", state_badge("RUNNING")
            when = f'{t(a["start"])} · running for {dur(a["start"])}'
        else:
            kind = OUTCOME_KIND.get(a["outcome"], "neutral")
            status = outcome_badge(a["outcome"]) + f' <span class="muted">executed {a["executed"]}</span>'
            when = f'{t(a["start"])} · took {dur(round(a["start"] - a["end"], 1))}'
        extra = f'<p class="att-err mono">{e(a["appError"])}</p>' if a.get("appError") else ""
        items.append(f'''<li class="att att-{kind}"><div class="att-head"><span class="att-n">Attempt {a["n"]}</span><span class="att-kind">{e(a["kind"])}</span>{status}</div>
<p class="att-when">{when}</p>{extra}
{kv([("Registration", ident(a["reg"], p, "registrations.html")), ("Instance", f'<span class="mono">{e(a["pod"])}</span>'), ("Node", f'<span class="mono">{a["node"]}</span>')], "kv-compact")}
<p class="att-note">{e(a["note"])}</p></li>''')
    return f'<ol class="timeline">{"".join(items)}</ol>'


def page_call(p):
    c = D.CALL_RUNNING
    actions = gate("operator", btn("Cancel call…", "btn-danger", "stop", 'command="show-modal" commandfor="dlg-cancel"'))
    summary = kv([
        ("Op", op_name(c["op"], "ops.html")),
        ("Contract", f'<a href="contracts.html" class="mono">{c["contract"]}</a> · revision {c["revision"]}'),
        ("Pattern · delivery", f'{mono(c["exchangePattern"])} · {mono(c["delivery"])}'),
        ("Tenant · scope", f'{mono(c["tenant"])} · {mono(c["scope"])}'),
        ("Client", mono(c["clientId"])),
        ("User", f'{mono(c["userSubject"])} <span class="muted">from {e(c["userIssuer"])}</span>'),
        ("Idempotency key", ident(c["idempotencyKey"], p)),
        ("Trace", ident(c["traceId"], p)),
        ("Caller node", mono(c["callerNode"])),
        ("Stop grace", c["stopGrace"]),
    ])
    progress = (f'<div class="progress-block"><div class="progress-row"><span class="progress-label">Progress</span>'
                f'<progress max="100" value="{c["progress"]}" aria-label="Progress reported by the Handler">{c["progress"]} %</progress>'
                f'<span class="num strong">{c["progress"]} %</span></div><p class="muted">reported by the Handler {ago(c["progressAt"])}</p></div>')
    clock = (f'<div class="deadline-block"><div class="progress-row"><span class="progress-label">Deadline</span>'
             f'<span class="bar bar-warn"><span class="bar-track" aria-hidden="true"><span class="bar-fill" style="--v:53%"></span></span>'
             f'<span class="bar-text">{t(-14, "in 14 s")} · 16 s of 30 s used</span></span></div></div>')
    status = (f'<div class="status-strip">{state_badge("RUNNING")}<span>Attempt <strong>2</strong> of up to 4 (1 redelivery of 3 used)</span>'
              f'<span>Admitted {t(c["admitted"])}</span><span>Group {mono("orders")}</span></div>')
    explain = p.explain("Attempt 1 lost its lease when its Responder went silent. The op is delivered at least once, so Ostrel redelivered the call to another Responder of the same group.")
    tl = panel("Attempts", timeline_svg(c, 16, -14) + attempts_list(p, c, 16), sub="Branch: unicast (one branch)")
    payload = panel("Payloads", f'<p class="muted">{icon("lock")} This op is not <code class="mono">inspectable</code>, so its request and result cannot be revealed here, even by an admin.</p>')
    crumbs = [("Calls", "calls.html"), (short_id(c["callId"]), None)]
    head = p.page_head(full_ident(c["callId"], p), "Orders/Create · started 16 s ago", actions, crumbs=crumbs, title_text="Call " + c["callId"])
    return head + status + explain + f'<div class="cols cols-detail"><div class="col-main">{progress}{clock}{tl}</div><div class="col-side">{panel("Call", summary)}{payload}</div></div>' + cancel_dialog(c["callId"]) + toast()


def page_call_done(p):
    c = D.CALL_DONE
    outcome = (f'<div class="outcome-block">{outcome_badge("OK")}<span>executed <strong>YES</strong></span><span>2 attempts</span>'
               f'<span>ended {t(c["ended"])}</span><span>took 2.7 s</span></div>')
    summary = kv([
        ("Op", op_name(c["op"], "op.html")),
        ("Contract", f'<a href="contract.html" class="mono">{c["contract"]}</a> · revision {c["revision"]}'),
        ("Tenant · scope", f'{mono(c["tenant"])} · {mono(c["scope"])}'),
        ("Client", mono(c["clientId"])),
        ("Pinned group", mono(c["pinnedGroup"]) + ' <span class="muted">from the op\'s target</span>'),
        ("Idempotency key", ident(c["idempotencyKey"], p) + ' <a href="dedup.html">look up</a>'),
        ("Trace", ident(c["traceId"], p)),
        ("Caller node", mono(c["callerNode"])),
    ])
    reveal = f'''<div class="reveal" data-reveal>
<p>This op is <code class="mono">inspectable</code>. Revealing decrypts the payload on the node and records <code class="mono">payload.viewed</code> with your name.</p>
<div class="reveal-actions">{gate("admin", btn("Reveal request", "", "eye", 'data-reveal-btn="request"'), "Only an admin may reveal payloads")}{gate("admin", btn("Reveal result", "", "eye", 'data-reveal-btn="result"'), "Only an admin may reveal payloads")}</div>
<pre class="code reveal-out" data-reveal-out="request" hidden tabindex="0"><code>{{
  "requestId": "4f1d2c8e-7b3a-4e69-9c10-5a2b8d6e3f71",
  "customerId": "cus_88213",
  "tenantRegion": "us",
  "lines": [ {{ "sku": "PLAN-PRO-12M", "quantity": 1, "unitMinor": 189900 }} ]
}}</code></pre>
<pre class="code reveal-out" data-reveal-out="result" hidden tabindex="0"><code>{{
  "id": "inv_2026_000184417",
  "customerId": "cus_88213",
  "state": "INVOICE_STATE_ISSUED",
  "totalMinor": "189900",
  "currency": "USD",
  "taxRegion": "US-NY"
}}</code></pre></div>'''
    crumbs = [("Calls", "calls.html"), (short_id(c["callId"]), None)]
    head = p.page_head(full_ident(c["callId"], p), "Invoices/Issue · completed", "", crumbs=crumbs, title_text="Call " + c["callId"])
    explain = p.explain("The first attempt returned the declared error TaxServiceBusy marked retryable, which vouches that nothing was committed; the op retries on APP_ERROR_RETRYABLE, so Ostrel tried again on a different Responder.")
    tl = panel("Attempts", timeline_svg(c, 64, 61.3) + attempts_list(p, c, 64))
    return head + outcome + explain + f'<div class="cols cols-detail"><div class="col-main">{tl}{panel("Payloads", reveal)}</div><div class="col-side">{panel("Call", summary)}</div></div>' + toast()


def page_ops(p):
    rows, rcls = [], []
    for o in D.OPS:
        validity = '<span class="badge oc oc-ok">' + icon("check") + 'valid</span>' if o["valid"] else '<span class="badge oc oc-bad">' + icon("x") + 'INVALID</span>'
        if o["deprecated"]:
            validity += ' <span class="tag">deprecated</span>'
        rows.append([op_name(o["op"], op_link(o["op"])), mono(o["pattern"]), mono(o["dispatch"]), mono(o["delivery"]), validity, tags(o["expose"]),
                     f'<span class="num">{o["liveGroups"]}</span>', f'<span class="num">{o["liveRegistrations"]}</span>',
                     f'<span class="num{" num-bad" if o["queued"] > 10 else ""}">{o["queued"]}</span>'])
        rcls.append("row-bad" if not o["valid"] or o["queued"] > 10 else "")
    cols = [("Op", ""), ("Pattern", ""), ("Dispatch", ""), ("Delivery", ""), ("Validity", ""), ("Expose", ""), ("Groups", "num"), ("Registrations", "num"), ("Queued", "num")]
    explain = p.explain("Every rpc of every contract the cluster holds. An op is INVALID when its effective policy breaks a semantic rule or a cap under the current config; its calls are rejected until that is fixed.")
    kpis = p.kpis([kpi("Ops", "15", None, "in 5 contracts"), kpi("INVALID", "1", None, "Ledger/Post", "bad"), kpi("Deprecated", "2", None, "still served")])
    filt = '<form class="filters" role="search" aria-label="Filter ops"><label class="field field-inline"><span class="field-label">Find</span><input type="search" name="q" placeholder="op or contract" data-slash-focus></label><label class="field field-inline check"><input type="checkbox" name="invalid"> <span>INVALID only</span></label></form>'
    return p.page_head("Ops", "15 ops in 5 contracts", "") + explain + kpis + filt + table("Ops", cols, rows, "tbl-ops", row_cls=rcls)


def page_op(p):
    o = D.OPS[0]
    groups = {}
    for g, path, v, s in D.POLICY:
        groups.setdefault(g, []).append((path, v, s))
    rows = []
    for g, fields in groups.items():
        rows.append(f'<tr class="row-group"><th scope="rowgroup" colspan="3">{e(g)}</th></tr>')
        for path, v, s in fields:
            rows.append(f'<tr><th scope="row" class="mono">{e(path)}</th><td data-label="Value" class="mono">{e(v)}</td><td data-label="Source">{layer_badge(s)}</td></tr>')
    for gname, v, s in D.GROUP_MAX_IN_FLIGHT:
        rows.append(f'<tr><th scope="row" class="mono">group_max_in_flight<span class="muted"> · {gname}</span></th><td data-label="Value" class="mono">{v}</td><td data-label="Source">{layer_badge(s)}</td></tr>')
    policy = (f'<div class="tbl-wrap" role="region" aria-labelledby="t-policy" tabindex="0"><table class="tbl tbl-policy"><caption id="t-policy" class="visually-hidden">Effective policy of Invoices/Issue, field by field, with the layer that supplied each value</caption>'
              f'<thead><tr><th scope="col">Field</th><th scope="col">Effective value</th><th scope="col">Source layer</th></tr></thead><tbody>{"".join(rows)}</tbody></table></div>'
              f'<details class="more"><summary>Streaming fields <span class="muted">(not used by a request-response op)</span></summary>'
              + kv([(mono(k), f'{mono(v)} {layer_badge("builtin")}') for k, v in D.STREAM_POLICY], "kv-compact") + '</details>')
    legend = '<ol class="legend" aria-label="Policy layers, lowest first; a higher layer wins for every field it sets">' + "".join(
        f'<li>{layer_badge(k)}<span class="legend-text">{e(n)}<span class="muted"> — {e(d)}</span></span></li>' for k, n, d in D.LAYERS) + "</ol>"
    grows = []
    for g in D.OP_GROUPS:
        grows.append([mono(g["group"]), f'<span class="num">{g["liveRegistrations"]}</span>', bar(g["advertisedCredits"], g["capacity"]),
                      f'<span class="num">{g["runningAttempts"]}</span>', f'<span class="num{" num-bad" if g["queued"] else ""}">{g["queued"]}</span>'])
    gt = table("Live groups of Invoices/Issue", [("Group", ""), ("Registrations", "num"), ("Advertised credits", ""), ("Running", "num"), ("Queued", "num")], grows)
    expose = table("Expose and servability", [("Label", ""), ("Listeners serving it", ""), ("Servable", "")],
                   [[mono("public"), tags(["public-grpc", "public-http"]), yesno(True)], [mono("internal"), tags(["internal-grpc"]), yesno(True)]])
    head = p.page_head(op_name(o["op"]), "request-response · unicast · at least once", link_btn("Calls of this op", "calls.html", "btn-ghost", "calls"),
                       crumbs=[("Ops", "ops.html"), ("Invoices/Issue", None)], title_text="Op acme.billing.v1.Invoices/Issue")
    status = (f'<div class="status-strip"><span class="badge oc oc-ok">{icon("check")}valid</span><span>contract <a class="mono" href="contract.html">acme.billing.v1</a> · revision 7</span>'
              f'<span>2 live groups · 6 registrations</span><span class="badge oc oc-bad">{icon("x")}invoicing-eu out of credits</span></div>')
    explain = p.explain("Each value below is what Ostrel applies to a new call of this op. Its badge names the layer that supplied it; layers are merged from built-in defaults up to group overrides, and a caller may only tighten some fields.")
    kpis = p.kpis([kpi("In flight", "52", [30, 33, 37, 40, 43, 45, 47, 48, 50, 51, 52, 52], "48 in invoicing-eu"),
                   kpi("Queued", "37", D.GAUGES["queue"]["series"], "invoicing-eu", "bad"),
                   kpi("Free credits", "12", [24, 22, 20, 18, 17, 15, 14, 13, 12, 12, 12, 12], "all in invoicing-us", "warn")])
    return head + status + explain + kpis + f'<div class="cols cols-detail"><div class="col-main">{panel("Effective policy", policy, sub="One row per Op Policy field")}</div><div class="col-side">{panel("Layers", legend)}{panel("Groups", gt)}{panel("Expose", expose)}</div></div>'


def page_registrations(p):
    grows, gcls = [], []
    for g in D.GROUPS:
        grows.append([mono(g["group"]), f'<a class="mono" href="contracts.html">{g["contract"]}</a>', f'<span class="num">{g["regs"]}</span>',
                      bar(g["credits"], g["capacity"]), spark(g["trend"], label=series_label("Free credits of " + g["group"], g["trend"]), w=80, h=20),
                      f'<span class="num">{g["running"]}</span>', f'<span class="num{" num-bad" if g["queued"] > 10 else ""}">{g["queued"]}</span>'])
        gcls.append("row-bad" if g["credits"] == 0 else "")
    gt = table("Groups", [("Group", ""), ("Contract", ""), ("Registrations", "num"), ("Advertised credits", ""), ("Last minute", "spark-cell"), ("Running", "num"), ("Queued", "num")], grows, row_cls=gcls)
    rows, rcls = [], []
    for r in D.REGISTRATIONS:
        lease = f'<span class="{"lease-low" if r["leaseLeft"] < 5 else ""}">{t(-r["leaseLeft"], "in " + str(r["leaseLeft"]) + " s")}</span>'
        rm = gate("operator", btn("Remove…", "btn-sm btn-danger-ghost", "trash", f'command="show-modal" commandfor="dlg-remove" data-reg="{r["regId"]}"'))
        rows.append([ident(r["regId"], p) + f'<span class="cell-sub">client {e(r["clientId"])}</span>',
                     mono(r["group"]) + f'<span class="cell-sub">on {D.NODES[r["node"]]["name"]}</span>',
                     f'<span class="ops-count" title="{e(", ".join(r["ops"]))}">{len(r["ops"])} ops</span>',
                     f'<span class="num{" num-bad" if r["advertisedCredits"] == 0 else ""}">{r["advertisedCredits"]}</span><span class="muted"> / {r["capacity"]}</span>',
                     pills(r["labels"]), mono(r["sdk"]) + (' <span class="tag tag-warn">older</span>' if r["sdk"].endswith("1.4.1") else ""), lease, rm])
        rcls.append("row-bad" if r["advertisedCredits"] == 0 else "")
    cols = [("Registration", ""), ("Group", ""), ("Ops", ""), ("Credits <span class=\"muted\">free / capacity</span>", "num"), ("Instance labels", ""), ("SDK", ""), ("Lease", ""), ("", "actions")]
    filt = ('<form class="filters" role="search" aria-label="Filter registrations">'
            '<label class="field field-inline"><span class="field-label">Op</span><select name="op"><option value="">Any op</option><option>acme.billing.v1.Invoices/Issue</option><option>acme.orders.v1.Orders/Create</option></select></label>'
            '<label class="field field-inline"><span class="field-label">Group</span><select name="group"><option value="">Any group</option>' + "".join(f'<option>{g["group"]}</option>' for g in D.GROUPS) + '</select></label>'
            '<label class="field field-inline"><span class="field-label">Node</span><select name="node"><option value="">Any node</option>' + "".join(f'<option>{n["name"]}</option>' for n in D.NODES) + '</select></label></form>')
    explain = p.explain("A registration is one Responder Session saying it serves some ops in a group with a capacity. Advertised credits are how many more invocations it will take right now; they are approximate by design.")
    kpis = p.kpis([kpi("Registrations", "19", None, "from 4 clients"), kpi("Free credits", "139", D.GAUGES["credits"]["series"], "of 368 capacity"),
                   kpi("Groups without credit", "1", None, "invoicing-eu", "bad")])
    return p.page_head("Registrations", "Groups, credits and the Responder instances behind them", live_bar(p)) + explain + kpis + \
        callout("bad", "invoicing-eu has no free credits", "Every registration of the group reports 0. Add instances of <span class=\"mono\">invoice-svc</span> in the EU, or raise the group override of 48 if the Responders can take more.") + \
        panel("Groups", gt) + panel("Registrations", filt + table("Registrations", cols, rows, "tbl-regs", row_cls=rcls), sub="19 live · leases renew every 5 s") + remove_dialog() + toast()


def page_contracts(p):
    rows = []
    for c in D.CONTRACTS:
        rows.append([f'<a class="mono strong" href="{"contract.html" if c["package"] == "acme.billing.v1" else "contracts.html"}">{c["package"]}</a>',
                     f'<span class="num">{c["revision"]}</span>' + (' <span class="tag tag-warn">forced</span>' if c["forced"] else ""),
                     f'<span class="num">{c["opCount"]}</span>', f'<span class="num">{c["deprecatedOpCount"]}</span>',
                     mono(c["pushedBy"]), t(c["pushedAt"]), f'<span class="mono hash" title="{c["contentHash"]}">{c["contentHash"][:19]}…</span>'])
    cols = [("Contract", ""), ("Revision", "num"), ("Ops", "num"), ("Deprecated", "num"), ("Pushed by", ""), ("Pushed", ""), ("Content hash", "")]
    explain = p.explain("A contract is one protobuf package with its major version. Each accepted push is a new revision; a breaking change within a major version is refused unless an admin forces it.")
    actions = link_btn("Check a contract", "contract-check.html", "btn-primary", "upload")
    return p.page_head("Contracts", "5 contracts · latest revision of each", actions) + explain + table("Contracts", cols, rows, "tbl-contracts")


def page_contract(p):
    c = D.CONTRACTS[0]
    ops = table("Ops of acme.billing.v1", [("Op", ""), ("Pattern", ""), ("Validity", "")],
                [[op_name(o["op"], op_link(o["op"])), mono(o["pattern"]), '<span class="badge oc oc-ok">' + icon("check") + 'valid</span>'] for o in D.BILLING_OPS])
    rrows = []
    for r in reversed(D.BILLING_REVISIONS):
        diff = f'<a class="nowrap" href="contract-diff.html">diff vs {r["revision"] - 1}</a>' if r["revision"] == 7 else (f'<span class="muted nowrap">diff vs {r["revision"] - 1}</span>' if r["revision"] > 1 else '<span class="muted">first</span>')
        rrows.append([f'<span class="num strong">{r["revision"]}</span>' + (' <span class="tag tag-warn">forced</span>' if r["forced"] else ""),
                      f'<span class="mono hash" title="{r["contentHash"]}">{r["contentHash"][:19]}…</span>', mono(r["pushedBy"]), t(r["pushedAt"]), diff])
    revs = table("Revision history", [("Revision", ""), ("Content hash", ""), ("Pushed by", ""), ("Pushed", ""), ("", "")], rrows)
    proto_lines = D.PROTO.split("\n")
    proto = '<pre class="code code-proto" tabindex="0" aria-label="Rendered .proto of revision 7"><code>' + "".join(
        f'<span class="ln" aria-hidden="true">{i + 1}</span>{e(l)}\n' for i, l in enumerate(proto_lines)) + '</code></pre>'
    actions = link_btn("Diff 7 against 6", "contract-diff.html", "", "diff") + gate("admin", btn("Delete…", "btn-danger-ghost", "trash", 'command="show-modal" commandfor="dlg-delete"'), "Only an admin may delete a contract")
    head = p.page_head(f'<span class="mono">{c["package"]}</span>', "revision 7 · 4 ops · pushed by p.santos 2 h ago (forced)", actions,
                       crumbs=[("Contracts", "contracts.html"), (c["package"], None)], title_text="Contract acme.billing.v1")
    local = '<nav class="local-nav" aria-label="On this page"><a href="#sec-ops">Ops</a><a href="#sec-revs">Revisions</a><a href="#sec-proto">.proto</a></nav>'
    summary = kv([("Latest revision", "7"), ("Content hash", ident(c["contentHash"], p)), ("Pushed by", mono(c["pushedBy"]) + " · forced"), ("Pushed", t(c["pushedAt"]))])
    return head + local + f'<div class="cols cols-detail"><div class="col-main">{panel("Ops", ops, "sec-ops")}{panel("Revisions", revs, "sec-revs")}{panel(".proto of revision 7", proto, "sec-proto", sub="regenerated from the descriptors; comments are not kept")}</div><div class="col-side">{panel("Latest", summary)}</div></div>' + delete_contract_dialog() + toast()


def page_diff(p):
    d = D.DIFF
    br = "".join(f'<li class="breaking">{icon("alert")}<div><p><code class="mono rule">{b["rule"]}</code> <span class="mono">{e(b["path"])}</span></p><p class="muted">{e(b["detail"])}</p></div></li>' for b in d["breaking"])
    glyph = {"added": ("+", "plus"), "removed": ("−", "minus"), "changed": ("~", "edit")}
    items = []
    for s in d["structural"]:
        g, ic = glyph[s["change"]]
        det = f' <span class="muted mono">{e(s["detail"])}</span>' if s.get("detail") else ""
        items.append(f'<li class="chg chg-{s["change"]}"><span class="chg-glyph" aria-hidden="true">{g}</span><span class="chg-el">{e(s["element"])}</span>'
                     f'<span class="mono chg-name">{e(s["name"])}</span><span class="chg-word">{s["change"]}</span>{det}</li>')
    picker = ('<form class="filters" aria-label="Choose revisions"><label class="field field-inline"><span class="field-label">Revision</span><select name="n"><option selected>7</option><option>6</option><option>5</option></select></label>'
              '<label class="field field-inline"><span class="field-label">against</span><select name="against"><option>7</option><option selected>6</option><option>5</option><option>4</option></select></label>'
              f'<button class="btn" type="submit">{icon("diff")}<span>Compare</span></button></form>')
    verdict = callout("bad", "Not compatible: 1 breaking change", "A push of revision 7 over 6 would be refused if every op of 6 were in use. Revision 7 was accepted because <span class=\"mono\">p.santos</span> forced it as an admin.")
    head = p.page_head('<span class="mono">acme.billing.v1</span> · 7 against 6', "structural diff and breaking-change report", "",
                       crumbs=[("Contracts", "contracts.html"), ("acme.billing.v1", "contract.html"), ("Diff", None)], title_text="Diff of acme.billing.v1, revision 7 against 6")
    explain = p.explain("Breaking changes are checked from the older revision to the newer as if every op of the older were in use. The structural list shows every element that was added, removed or changed.")
    return head + picker + explain + verdict + panel("Breaking changes", f'<ul class="breaking-list">{br}</ul>', sub="1 rule broken") + \
        panel("Structural changes", f'<ul class="chg-list">{"".join(items)}</ul>', sub="7 elements · messages, fields, enums, enum values, services, ops, options")


def page_check(p):
    steps = [("parse and link", "ok", ""), ("ownership", "ok", "acme.billing.* — rule allows team billing"), ("naming", "ok", ""), ("options", "ok", ""),
             ("semantic rules", "warn", "RETRY_SAFETY warning: Payments/Capture lists RESPONDER_FAILED in retry_on, which is ignored for AT_MOST_ONCE"),
             ("CEL", "ok", ""), ("caps", "ok", ""), ("servability", "ok", ""), ("breaking-change check", "ok", "against revision 7: none")]
    lis = "".join(f'<li class="step step-{k}">{icon(KIND_ICON[k], {"ok": "passed", "warn": "warning"}[k])}<span class="step-name">{n}</span><span class="step-note">{e(note)}</span></li>' for n, k, note in steps)
    form = f'''<form class="form-stack" action="contract-check.html">
<label class="field"><span class="field-label">Descriptor set <span class="field-hint">a FileDescriptorSet, as <code class="mono">buf build -o</code> or <code class="mono">protoc --descriptor_set_out --include_imports</code> writes it</span></span>
<input type="file" name="descriptor" accept=".binpb,.pb,.desc,application/octet-stream" required></label>
<label class="field"><span class="field-label">Package <span class="field-hint">optional; taken from the set when it holds one contract</span></span><input name="package" placeholder="acme.billing.v1" class="mono"></label>
<div class="form-actions"><button class="btn btn-primary" type="submit">{icon("check")}<span>Check</span></button><span class="muted">A check changes nothing. Pushing is done from CI with <code class="mono">ostrel contract push</code>.</span></div>
</form>'''
    result = f'<div class="check-result">{callout("warn", "Would be accepted with 1 warning", "acme.billing.v1 as revision 8 · sha256:51ac…e09d")}<ol class="steps">{lis}</ol></div>'
    head = p.page_head("Check a contract", "Dry-run of a push: the whole contract pipeline, no write", "", crumbs=[("Contracts", "contracts.html"), ("Check", None)])
    return head + f'<div class="cols cols-even"><div>{panel("Upload", form)}</div><div>{panel("Last result", result, sub="billing-v1.binpb · checked 1 min ago")}</div></div>'


def page_dedup(p):
    form = f'''<form class="form-stack" data-dedup>
<label class="field"><span class="field-label">Op</span><select name="op" required><option>acme.billing.v1.Invoices/Issue</option><option>acme.orders.v1.Orders/Create</option><option>acme.inventory.v1.Stock/Reserve</option></select></label>
<label class="field"><span class="field-label">Scope</span><input name="scope" value="billing" required class="mono"></label>
<label class="field"><span class="field-label">Idempotency key</span><input name="key" value="{D.DEDUP["key"]}" required class="mono"></label>
<div class="form-actions">{gate("operator", f'<button class="btn btn-primary" type="submit">{icon("search")}<span>Look up</span></button>')}</div></form>'''
    d = D.DEDUP
    record = kv([("Call", ident(d["callId"], p, "call-done.html")), ("State", '<span class="badge oc oc-ok">' + icon("check") + "COMPLETED</span>"),
                 ("Result cached", yesno(True)), ("Admitted", t(d["admitted"])), ("Expires", t(-d["expiresIn"], "in 23 h 58 min"))])
    out = (f'<div data-dedup-out><div class="skeleton-block" data-dedup-loading hidden aria-hidden="true"><span class="skeleton"></span><span class="skeleton"></span><span class="skeleton short"></span></div>'
           f'<div data-dedup-result>{record}<p class="muted">The request hash, the payload and the result are never shown.</p></div></div>')
    explain = p.explain("A dedup record ties an idempotency key, in its scope, to the call that claimed it. Look one up when a caller asks whether a request already ran.")
    return p.page_head("Dedup lookup", "Find the call an idempotency key belongs to", "") + explain + \
        f'<div class="cols cols-even"><div>{panel("Key", form)}</div><div>{panel("Record", out, sub="live; nothing is cached by the UI")}</div></div>'


def page_clients(p):
    rows = [[mono(c["clientId"]), yesno(c["enabled"], "enabled", "disabled"), pills(c["labels"]), tags(c["methods"])] for c in D.CLIENTS]
    explain = p.explain("The clients the registry knows. Secrets, hashes and key URLs never leave the node; only the names of the methods a client may authenticate with are shown.")
    return p.page_head("Clients", "8 clients in the registry", "") + explain + table("Clients", [("Client", ""), ("Status", ""), ("Labels", ""), ("Methods", "")], rows, "tbl-clients")


def page_nodes(p):
    lrows = [[mono(l["name"]), mono(l["kind"]), mono(l["bind"]), tags(l["expose"]), yesno(l["requireClientAuth"], "required", "not required"),
              yesno(l["acceptUserAuth"], "accepted", "not accepted"), yesno(l["tls"], "TLS", "plaintext")] for l in D.LISTENERS]
    lt = table("Listeners", [("Listener", ""), ("Kind", ""), ("Bind", ""), ("Expose", ""), ("Client auth", ""), ("User auth", ""), ("TLS", "")], lrows)
    kpis = p.kpis([kpi("Nodes alive", "3", None, "of 3"), kpi("Connections", "1,187", [1080, 1092, 1101, 1110, 1121, 1130, 1142, 1150, 1158, 1170, 1179, 1187], "all listeners"),
                   kpi("Sessions", "18", None, "Responder Sessions")])
    explain = p.explain("A node is alive while its lease at the Backend has not ended. Connections and sessions are what it published with its last lease renewal.")
    return p.page_head("Nodes", f"3 nodes on {D.BACKEND}", live_bar(p)) + explain + kpis + panel("Nodes", nodes_table(p)) + panel("Listeners", lt, sub="from the config this node started on")


def page_config(p):
    lines = D.CONFIG.replace("_env\"", "_env\"").split("\n")
    body = (f'<div class="status-strip"><span>hash {ident(D.CONFIG_HASH, p)}</span><span>same on all 3 nodes</span></div>'
            + callout("info", "Read-only", "The config changes through its ConfigMap and a rolling restart. Secrets appear as the <code class=\"mono\">_env</code> or <code class=\"mono\">_file</code> key that names them, never their value.")
            + '<pre class="code code-json" tabindex="0" aria-label="Effective config"><code>' + "".join(f'<span class="ln" aria-hidden="true">{i + 1}</span>{e(l)}\n' for i, l in enumerate(lines)) + '</code></pre>')
    return p.page_head("Config", "Effective config with every default applied", "") + page_gate("admin", body)


def page_audit(p):
    rows = []
    for a in D.AUDIT:
        oc = {"accepted": "ok", "denied": "bad", "unconfirmed": "warn"}[a["outcome"]]
        det = "".join(f'<span class="det"><span class="det-k">{e(k)}</span> {e(v)}</span>' for k, v in a["details"].items())
        rows.append([t(a["at"]), f'<span class="mono">{e(a["subject"])}</span><span class="cell-sub">{a["surface"]} · {a["ip"]}</span>', mono(a["action"]),
                     f'<span class="mono wrap">{e(a["target"])}</span>', f'<span class="dets">{det}</span>',
                     f'<span class="badge oc oc-{oc}">{icon(KIND_ICON[oc])}{a["outcome"]}</span>', ident(a["trace"], p)])
    filt = ('<form class="filters" role="search" aria-label="Filter the audit log"><label class="field field-inline"><span class="field-label">Action</span><select name="action"><option value="">Any action</option>'
            + "".join(f"<option>{x}</option>" for x in ["call.cancelled", "call.bulk_cancelled", "registration.force_removed", "contract.pushed", "contract.deleted", "payload.viewed", "control.denied"])
            + '</select></label><label class="field field-inline"><span class="field-label">Since</span><select name="since"><option>1 h</option><option>24 h</option><option selected>7 d</option><option>30 d</option></select></label></form>')
    explain = p.explain("Every write of the Admin API is recorded whether it was allowed or refused, with who, from where, on what, and the outcome. Records are kept for 30 days.")
    body = explain + filt + table("Audit events", [("When", ""), ("Actor", ""), ("Action", ""), ("Target", ""), ("Details", ""), ("Outcome", ""), ("Trace", "")], rows, "tbl-audit")
    return p.page_head("Audit log", "Newest first · kept 30 d", "") + page_gate("admin", body)


def page_error(p):
    body = f'''<div class="problem problem-error" role="alert">{icon("alert")}<div>
<h2>The Backend did not answer</h2>
<p>The node could not read the calls from Redis within its command timeout (2 s). Nothing was changed. The page will try again in 10 s.</p>
{kv([("Status", mono("503 Service Unavailable")), ("Type", mono("urn:ostrel:control:backend-unavailable")), ("Node", mono("ostrel-1")), ("Trace", ident("8e1f0a2b3c4d5e6f7a8b9c0d1e2f3a4b", p))], "kv-compact")}
<p class="problem-actions"><a class="btn btn-primary" href="calls.html">{icon("refresh")}<span>Try again</span></a><a class="btn btn-ghost" href="nodes.html">Check the nodes</a></p></div></div>'''
    return p.page_head("Calls", "", "") + body


def page_signin(p):
    return f'''<main id="main" class="signin">
<div class="signin-card">
<p class="brand-lockup">{p.brand_mark()}<span class="brand-name">Ostrel</span></p>
<h1>Sign in to <span class="mono">{D.CLUSTER}</span></h1>
<p class="muted">The control plane of this cluster signs you in with your organisation's identity provider. Your role (viewer, operator or admin) is decided from what it says about you.</p>
<a class="btn btn-primary btn-block" href="index.html">{icon("user")}<span>Sign in with id.acme.example</span></a>
<p class="signin-foot muted">Scripts and the command line use a token instead: <code class="mono">ostrel ctl login</code>.</p>
</div></main>'''


PAGES = [
    # file, nav id, title, builder
    ("index.html", "overview", "Overview", None),
    ("calls.html", "calls", "Calls", page_calls),
    ("calls-empty.html", "calls", "Calls", lambda p: page_calls(p, empty=True)),
    ("call.html", "calls", "Call", page_call),
    ("call-done.html", "calls", "Call", page_call_done),
    ("ops.html", "ops", "Ops", page_ops),
    ("op.html", "ops", "Invoices/Issue", page_op),
    ("registrations.html", "registrations", "Registrations", page_registrations),
    ("contracts.html", "contracts", "Contracts", page_contracts),
    ("contract.html", "contracts", "acme.billing.v1", page_contract),
    ("contract-diff.html", "contracts", "Diff", page_diff),
    ("contract-check.html", "contracts", "Check a contract", page_check),
    ("dedup.html", "dedup", "Dedup lookup", page_dedup),
    ("clients.html", "clients", "Clients", page_clients),
    ("nodes.html", "nodes", "Nodes", page_nodes),
    ("config.html", "config", "Config", page_config),
    ("audit.html", "audit", "Audit log", page_audit),
    ("error.html", "calls", "Calls", page_error),
]

NAV = [
    ("overview", "Overview", "index.html", "overview", None),
    ("calls", "Calls", "calls.html", "calls", "37 queued"),
    ("ops", "Ops", "ops.html", "ops", "1 invalid"),
    ("registrations", "Registrations", "registrations.html", "regs", "1 group"),
    ("contracts", "Contracts", "contracts.html", "contracts", None),
    ("dedup", "Dedup lookup", "dedup.html", "key", None),
    ("clients", "Clients", "clients.html", "clients", None),
    ("nodes", "Nodes", "nodes.html", "nodes", None),
    ("config", "Config", "config.html", "config", None),
    ("audit", "Audit log", "audit.html", "audit", None),
]
NAV_ALERT = {"calls": ("37", "37 calls queued"), "ops": ("1", "1 op INVALID"), "registrations": ("1", "1 group out of credit")}
