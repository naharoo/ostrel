# 0643. A throttled call names its quota, and the HTTP edge tells the RateLimit fields from it

- Status: Accepted
- Date: 2026-12-17

## Context

The HTTP edge answered a throttled call with `Retry-After` and no `RateLimit-Policy` or `RateLimit`: the edge
sees an `Outcome`, and the `Outcome` carried the delay and not the quota that refused or what it allows
(ADR 0313). The spec lists both fields on a 429 and a 503 `[SD]`.

## Decision

- `Outcome` gains `quota_limit` (field 10), a `QuotaLimit { quota, limit, window }`, in the proto and in the
  spec's two copies of the message. It is filled for a call refused by a quota and for no other outcome.
- The admission fills it from the terms of the quota it applied to the call, found by the name the refusal
  carries: a rate quota's `limit` is its burst and its `window` the time that burst takes to refill at its rate
  (`burst / rate_per_second`); a concurrency quota's `limit` is its maximum in flight and it has no window.
  Where the name is not among the quotas applied (never so today) there is no `quota_limit`.
- The HTTP edge writes, from `quota_limit` and the answer's own `Retry-After`:
  `RateLimit-Policy: "<quota>";q=<limit>;w=<window seconds>` and `RateLimit: "<quota>";a=0;w=<Retry-After
  seconds>`. A window is told in whole seconds, rounded up, never below 1; a concurrency quota's policy has no
  `w`. `a` is always 0: the call was refused because nothing was available.
- The syntax is that of version 12 of the IETF draft "RateLimit header fields for HTTP" (20 November 2026),
  where the `RateLimit` item's parameters are `a` (available, required) and `w` (window); drafts 08 to 11
  called them `r` and `t`. A later draft that renames them again changes this line, not a compatibility
  layer.
- **A 503 carries neither field.** No quota refuses with a 503 (a quota is a 429), so a 503 names none, and an
  invented policy name would tell a client something false. The HTTP edge's own refusal of a user that holds
  the most event streams is a 429 without a quota and carries `Retry-After` only.
- The terms are the quota's own, cluster-wide: a node that enforces a share of a `local` quota tells the
  quota's terms, not its share.
- The Admin API's outcome view lists fields it shows, and does not show this one.

## Consequences

- A client that reads the draft's fields can back off by policy; one that reads `Retry-After` is unchanged.
- gRPC callers get the field too, and the SDK may read it: a wire addition no peer has to be told about,
  as nothing of Ostrel is deployed.
