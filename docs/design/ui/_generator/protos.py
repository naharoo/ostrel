"""The shell (navigation model), page head and Overview of 05 Product, the direction the maintainer chose."""

from html import escape as e

import components as C
import data as D
from components import icon, panel, kpi, spark, series_label, live_bar
from shared import doc


def theme_toggle(cls="theme-toggle", text=False):
    t = '<span class="theme-text">Theme</span>' if text else '<span class="visually-hidden">Theme</span>'
    return (f'<button type="button" class="{cls}" data-theme-toggle aria-label="Switch theme">'
            f'<svg class="ico ico-sun" aria-hidden="true"><use href="#i-sun"/></svg><svg class="ico ico-moon" aria-hidden="true"><use href="#i-moon"/></svg>{t}</button>')


def role_select(label="Preview role"):
    return (f'<label class="role-preview"><span class="role-preview-label">{label}</span><select data-role-select>'
            '<option value="viewer">viewer</option><option value="operator" selected>operator</option><option value="admin">admin</option></select></label>')


def user_menu(pid="user-menu", trigger_cls="user-btn", initials="MO"):
    return (f'<button type="button" class="{trigger_cls}" popovertarget="{pid}" aria-label="Account: mara.okafor">'
            f'<span class="avatar" aria-hidden="true">{initials}</span><span class="user-name">mara.okafor</span><span class="user-role" data-role-name>operator</span></button>'
            f'<div id="{pid}" popover class="menu"><p class="menu-head"><strong>mara.okafor</strong><span class="muted">roles: viewer, operator</span></p>'
            f'{role_select()}<p class="menu-note muted">The preview shows what each role sees. It is not part of the product.</p>'
            f'<a class="menu-item" href="signin.html">{icon("logout")}<span>Sign out</span></a></div>')


def crumbs_html(crumbs):
    if not crumbs:
        return ""
    lis = "".join(f'<li><a href="{h}">{e(t)}</a></li>' if h else f'<li aria-current="page">{e(t)}</li>' for t, h in crumbs)
    return f'<nav class="crumbs" aria-label="Breadcrumb"><ol>{lis}</ol></nav>'


def area_chart(a, b, w=640, h=180, labels=("Calls / s", "Failed / min")):
    """Two series on one time axis: a as an area, b as a line on its own scale."""
    pad_l, pad_b, pad_t = 34, 22, 10
    iw, ih = w - pad_l - 8, h - pad_b - pad_t
    amax = max(a) * 1.15
    bmax = max(b) * 1.3 or 1
    def pts(s, mx): return [(pad_l + i * iw / (len(s) - 1), pad_t + ih - v / mx * ih) for i, v in enumerate(s)]
    pa, pb = pts(a, amax), pts(b, bmax)
    la = " ".join(f"{x:.1f},{y:.1f}" for x, y in pa)
    lb = " ".join(f"{x:.1f},{y:.1f}" for x, y in pb)
    grid = ""
    for i in range(4):
        y = pad_t + ih * i / 3
        val = round(amax * (1 - i / 3))
        grid += f'<line class="ch-grid" x1="{pad_l}" y1="{y:.1f}" x2="{w - 8}" y2="{y:.1f}"/><text class="ch-tick" x="{pad_l - 6}" y="{y + 4:.1f}" text-anchor="end">{val}</text>'
    xt = "".join(f'<text class="ch-tick" x="{pad_l + i * iw / 3:.1f}" y="{h - 6}" text-anchor="middle">{lbl}</text>' for i, lbl in enumerate(["−60 s", "−40 s", "−20 s", "now"]))
    desc = f"{labels[0]} rose from {a[0]} to {a[-1]} over the last minute; {labels[1]} rose from {b[0]} to {b[-1]}."
    return (f'<figure class="chart"><svg viewBox="0 0 {w} {h}" role="img" aria-label="{e(desc)}">{grid}'
            f'<polygon class="ch-area" points="{pad_l},{pad_t + ih} {la} {w - 8},{pad_t + ih}"/><polyline class="ch-line" points="{la}"/>'
            f'<polyline class="ch-line2" points="{lb}"/>{xt}</svg>'
            f'<figcaption class="chart-legend"><span class="lg lg-a">{labels[0]}</span><span class="lg lg-b">{labels[1]}</span></figcaption></figure>')


def donut(value, total, label):
    pct = 0 if total == 0 else value / total
    r, c = 16, 2 * 3.14159 * 16
    fill = f'<circle class="donut-fill" cx="20" cy="20" r="{r}" stroke-dasharray="{pct * c:.1f} {c:.1f}" transform="rotate(-90 20 20)"/>' if value else ""
    return f'<svg class="donut" viewBox="0 0 40 40" role="img" aria-label="{e(label)}"><circle class="donut-track" cx="20" cy="20" r="{r}"/>{fill}</svg>'


GAUGE_HREF = {"in_flight": "calls.html", "queue": "calls.html", "credits": "registrations.html", "registrations": "registrations.html", "rate": "calls.html", "errors": "calls.html"}


class Proto:
    folder = ""
    theme = None

    @property
    def css(self):
        return type(self).folder
    name = ""
    short_ids = True
    copy_buttons = False
    show_explain = False
    show_kpis = False
    body_cls = ""

    def explain(self, text):
        return f'<p class="explain">{text}</p>' if self.show_explain else ""

    def kpis(self, items):
        return f'<div class="stats stats-strip">{"".join(items)}</div>' if self.show_kpis else ""

    def brand_mark(self):
        return ('<svg class="brand-mark" viewBox="0 0 32 32" aria-hidden="true"><circle cx="16" cy="16" r="11" fill="none" stroke="currentColor" stroke-width="3"/>'
                '<circle cx="16" cy="16" r="3.5" fill="currentColor"/><path d="M16 1v6M16 25v6" stroke="currentColor" stroke-width="3"/></svg>')

    def page_head(self, title, sub, actions, crumbs=None, title_text=None):
        s = f'<p class="page-sub">{sub}</p>' if sub else ""
        a = f'<div class="page-actions">{actions}</div>' if actions else ""
        return f'<header class="page-head">{crumbs_html(crumbs)}<div class="page-head-row"><div class="page-titles"><h1>{title}</h1>{s}</div>{a}</div></header>'

    def nav_items(self, active, cls="nav", with_alerts=True, keys=False):
        lis = []
        for nid, label, href, ic, _ in C.NAV:
            cur = ' aria-current="page"' if nid == active else ""
            alert = C.NAV_ALERT.get(nid) if with_alerts else None
            al = f'<span class="nav-alert" title="{alert[1]}"><span class="visually-hidden">: {alert[1]}</span><span aria-hidden="true">{alert[0]}</span></span>' if alert else ""
            k = ""
            if keys:
                k = f' data-key="{KEYS[nid]}"'
            lis.append(f'<li><a href="{href}"{cur}{k}>{icon(ic)}<span class="nav-label">{label}</span>{al}</a></li>')
        return f'<ul class="{cls}">{"".join(lis)}</ul>'

    def gauge_kpis(self, keys=("in_flight", "queue", "credits", "registrations", "rate", "errors")):
        out = []
        for k in keys:
            g = D.GAUGES[k]
            kind = "bad" if g.get("bad") else ""
            val = f'<span data-tick="1" data-value="{g["now"]}">{g["now"]}</span>' if k == "queue" else str(g["now"])
            delta = g["now"] - g["series"][0]
            note = ("+" if delta > 0 else "") + f"{delta} in a minute" if delta else "steady"
            out.append(kpi(g["label"], val, g["series"], note, kind, GAUGE_HREF[k], g["unit"]))
        return out

    def page(self, file, nav, title, body):
        return doc(title, self.shell(nav, body, file), self.body_cls)


KEYS = {"overview": "o", "calls": "c", "ops": "p", "registrations": "r", "contracts": "k", "dedup": "d", "clients": "l", "nodes": "n", "config": "f", "audit": "a"}


# ---------------------------------------------------------------- 05 Product
class Product(Proto):
    folder = "05-product"
    theme = "harbor"
    name = "Product"
    copy_buttons = True
    body_cls = "p-product"

    def brand_mark(self):
        return ('<svg class="brand-mark" viewBox="0 0 32 32" aria-hidden="true"><rect width="32" height="32" rx="9" fill="var(--accent)"/>'
                '<circle cx="16" cy="16" r="7.5" fill="none" stroke="var(--on-accent)" stroke-width="2.6"/><circle cx="16" cy="16" r="2.4" fill="var(--on-accent)"/></svg>')

    def shell(self, active, body, file):
        sections = [("Traffic", ["overview", "calls", "ops", "registrations"]), ("Registry", ["contracts", "dedup"]), ("Cluster", ["nodes", "clients", "config", "audit"])]
        nav = {n[0]: n for n in C.NAV}
        groups = []
        for title, ids in sections:
            lis = []
            for nid in ids:
                _, label, href, ic, _ = nav[nid]
                cur = ' aria-current="page"' if nid == active else ""
                al = C.NAV_ALERT.get(nid)
                badge = f'<span class="nav-alert" title="{al[1]}"><span class="visually-hidden">: {al[1]}</span><span aria-hidden="true">{al[0]}</span></span>' if al else ""
                lis.append(f'<li><a href="{href}"{cur} title="{label}">{icon(ic)}<span class="nav-label">{label}</span>{badge}</a></li>')
            groups.append(f'<li class="nav-group"><span class="nav-group-title">{title}</span><ul class="nav">{"".join(lis)}</ul></li>')
        cmds = [(label, href) for _, label, href, _, _ in C.NAV] + [("Call c_…14d3b7 · Orders/Create", "call.html"), ("Op Invoices/Issue", "op.html"), ("Contract acme.billing.v1", "contract.html"), ("Sign out", "signin.html")]
        items = "".join(f'<li><a href="{h}">{e(l)}</a></li>' for l, h in cmds)
        return f'''<a class="skip" href="#main">Skip to content</a>
<div class="app">
<aside class="rail" aria-label="Sidebar">
<div class="rail-head"><a class="brand" href="index.html">{self.brand_mark()}<span class="brand-text"><span class="brand-name">Ostrel</span><span class="brand-cluster">{D.CLUSTER}</span></span></a>
<button type="button" class="icon-btn rail-toggle" data-rail-toggle aria-expanded="true" aria-label="Collapse sidebar">{icon("panel")}</button></div>
<nav aria-label="Main"><ul class="nav-groups">{"".join(groups)}</ul></nav>
<div class="rail-foot">{user_menu()}</div>
</aside>
<div class="stage">
<header class="topline">
<button type="button" class="search-btn" command="show-modal" commandfor="palette">{icon("search")}<span>Jump to…</span><kbd>Ctrl K</kbd></button>
<span class="env-pill">{icon("alert")}<span>1 problem</span></span>
{theme_toggle("icon-btn")}
</header>
<main id="main" class="main" tabindex="-1">{body}</main>
</div>
</div>
<dialog id="palette" class="dlg palette" aria-labelledby="palette-title" closedby="any">
<h1 id="palette-title" class="visually-hidden">Jump to</h1>
<label class="palette-input">{icon("search")}<input type="text" placeholder="Pages, calls, ops, contracts" aria-label="Jump to" autofocus autocomplete="off"></label>
<ul class="palette-list">{items}</ul></dialog>'''

    def overview(self):
        g = D.GAUGES
        att = "".join(
            f'<li class="issue issue-{k}"><span class="issue-icon">{icon(C.KIND_ICON[k])}</span><div class="issue-body"><p class="issue-title"><span class="visually-hidden">{ {"bad": "Problem", "warn": "Warning", "info": "Notice"}[k]}: </span>{ti}</p><p class="issue-text">{b}</p></div>'
            f'<a class="btn btn-sm" href="{h}">{l}</a></li>'
            for k, ti, b, h, l in C.attention_items(self))
        nodes = "".join(
            f'<li class="node-row"><span class="node-id"><span class="mono strong">{n["name"]}</span><span class="cell-sub">v{n["version"]}' + (' · previous' if n["version"] != "1.4.2" else "") + f'</span></span>{C.health_badge(n["health"])}'
            f'{spark(n["calls"], label=series_label("Calls per second on " + n["name"], n["calls"], "/s"), w=72, h=22)}<span class="num">{n["connections"]}<span class="cell-sub">conn</span></span></li>'
            for n in D.NODES)
        cap = "".join(f'<li class="cap-row"><span class="mono">{gr["group"]}</span>{C.bar(gr["credits"], gr["capacity"])}</li>' for gr in D.GROUPS)
        mini = "".join(self.gauge_kpis(("in_flight", "queue", "credits", "registrations")))
        return (self.page_head("Overview", f'Everything happening in <span class="mono">{D.CLUSTER}</span> right now', live_bar(self))
                + f'<div class="stats stats-row">{mini}</div>'
                + f'<div class="cols cols-ov"><div class="col-main">'
                + panel("Needs attention", f'<ul class="issues">{att}</ul>', sub="Sorted by severity")
                + panel("Traffic", area_chart(g["rate"]["series"], g["errors"]["series"]), sub=f'{g["rate"]["now"]} calls/s · {g["errors"]["now"]} failed/min')
                + panel("Recent calls", C.recent_calls(self), actions=C.link_btn("All calls", "calls.html", "btn-ghost btn-sm"))
                + f'</div><div class="col-side">'
                + panel("Nodes", f'<ul class="node-rows">{nodes}</ul>', actions=C.link_btn("Details", "nodes.html", "btn-ghost btn-sm"))
                + panel("Capacity", f'<ul class="cap-rows">{cap}</ul>', sub="Advertised credits free, per group")
                + '</div></div>')


HARBOR = Product()
