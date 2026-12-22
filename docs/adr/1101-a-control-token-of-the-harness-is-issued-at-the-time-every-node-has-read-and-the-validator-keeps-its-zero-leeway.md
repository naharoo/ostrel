# 1101. A control token of the harness is issued at the time every node has read, and the validator keeps its zero leeway

- Status: Accepted
- Date: 2026-12-22

## Context

A listing through the Admin API failed about one run in twelve with 401 "the bearer token is not valid". The audit
record of the refusing node gave the reason: "the token was issued in the future".

The claim check refuses an `iat` later than `now + max(clock_skew, issued_at_leeway)`. The control issuers pass
`issued_at_leeway: Duration::ZERO`, and the node's `now` is the wall time of its clock. Neither is at fault. The
cluster of a scenario on the manual clock has one file of offsets; `Cluster::move_clock` writes the move into it
and only nudges each node, "without waiting for it to have followed". `Cluster::admin_token` took `iat` from the
file (the start plus the offset it holds), so a token issued between the write and the moment a node's probe
thread adopted the move was issued in that node's future, by up to the whole move. It is a race between the
harness and its own nodes, not a skew between two hosts: a leeway of seconds would not bound it, since a move is
minutes or hours.

## Decision

`Cluster::admin_token_valid_for` issues the token at the time every running node has read: the start of the
clock plus the least offset a node has acknowledged (none acknowledged counts as no move), never more than the
offset the file holds. A node reads a move before it acknowledges it, so no node is behind that time. The expiry
stays `lifetime` after the time the clock was moved to, so the token lives exactly as long as before.

`issued_at_leeway` stays zero. A token accepted before it was issued is a window in production, and the
production clock does not move in steps a harness takes.

A test holds the race open without a sleep: `Cluster::move_clock_without_telling_the_nodes` moves the file and
nudges no node, which then reads nothing until it is nudged.

## Consequences

A token minted while a node lags is issued in that node's past, which the validator accepts. The token of a node
that never acknowledged is issued at the start of the clock. No production code and no configuration changes.
Another harness that issues tokens from the file's time must use the time the nodes have read.

## Alternatives considered

- A non-zero `issued_at_leeway` on the control issuers: weakens a security check for every deployment to fix a
  harness race, and cannot cover a move of hours.
- Waiting in `admin_token` until every node has read the move: the function is synchronous, a held node never
  acknowledges, and a scenario that holds a node's Backend would stall.
