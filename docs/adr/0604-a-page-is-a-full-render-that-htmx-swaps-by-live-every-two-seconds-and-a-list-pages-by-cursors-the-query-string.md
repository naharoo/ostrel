# 0604. A page is a full render that htmx swaps by `#live` every two seconds, and a list pages by cursors the query string keeps

- Status: Accepted
- Date: 2026-12-17

## Context

§29.2 has live views refresh by htmx polling every two seconds, and decision 2 says the pages' Previous returns through the cursors visited since the API has none backward. The Content-Security-Policy and `allowEval: false` forbid an `hx-trigger` filter expression, so a poll cannot be paused by one.

## Decision

A live page (Overview, a call that has not ended, a calls list that is not only of completed calls) wraps its body in `<div id="live" hx-get="<its own address>" hx-trigger="every 2s" hx-select="#live" hx-target="this" hx-swap="outerHTML">`: the server renders the whole page and the browser keeps `#live`. Polling pauses while the tab is hidden or after Pause, by cancelling the request in an `htmx:beforeRequest` handler of the product script. A finished call's page carries no `hx-trigger`. Next carries `cursor` and `prev`, the cursors of the pages visited, comma-joined and percent-encoded, and Previous pops the last: no backward cursor is added to the API. The `since` filter of the calls list takes `15m`, `1h` or `24h` and is sent as microseconds before the page's clock.

## Consequences

A poll costs a whole page's reads. A list that changes between two polls can move a row across a page boundary.

## Amendment (round F1)

Where the session has ended, a poll (an `HX-Request`) is answered `200` with `HX-Redirect` to the sign-in page, since a `303` would be followed by the request itself and its sign-in card would replace the live region. A payload the Reveal action shows is put in `#reveal-out`, which is outside `#live`, so the poll does not wipe it. A list the UI reads whole (ops, nodes, listeners) follows its cursors through at most eight pages of 500 and a page tells its reader where the cluster has more.

## Amendment (round F2)

A live region (`#live`) carries `hx-disinherit="hx-select hx-swap"`: the forms inside it (the Reveal form of a running call) would otherwise inherit `hx-select="#live"`, select it out of their own answer, and swap nothing, so a reveal on a call that polls showed nothing. Found by the browser scenario `what_a_reveal_showed_is_still_there_after_the_page_polled`.
