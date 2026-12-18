# 0224. The token endpoint's limits are configured by two keys and bucketed by source address and claimed client id

- Status: Accepted. Amended by [0225](0225-the-token-endpoints-limits-are-decided-on-the-monotonic-reading-of-the-node.md), [0586](0586-the-client-bucket-of-the-token-endpoint-is-spent-by-the-client-the-credential-authenticates.md)
- Date: 2026-12-10

## Context

The spec limits the token endpoint per `client_id` and per source IP, node-locally, at 20 requests a second with a
burst of 40, and names no config key for either number. An operator could not tune the limit, and a scenario could pin
that it exists and not its number. The limiter was already given the current time by the closure the composition
root hands the routes, which reads the node's clock; what was missing was the keys, a statement of what a bucket is
keyed by and what a request over its limit is answered.

## Decision

**Two keys under `auth.client`.** `token_rate_per_second` (integer, the steady rate) and `token_burst` (integer, how
many requests are admitted at one instant). They sit beside `token_ttl` and follow the names of the quota keys
(`rate_per_second`, `burst`) [SD].

**Absent means the default, never no limit.** Absent keys are 20 and 40. A zero is refused by validation with
`must be greater than zero`. A rate above 1,000,000 a second is refused with `must be at most 1000000`: the node
reads time in whole microseconds, and a faster rate would round the spacing of requests to nothing, which is no limit
by a number that looks like a large one. A burst is refused above 10,000 and above 60 seconds of the rate
(`token_burst <= token_rate_per_second * 60`) with `must be at most N`, N the lower of the two ceilings [SD]: a burst
of billions at one request a second would be a limit that admits everything for a century. A negative or overflowing
integer fails the parse (`invalid u32`). The limiter's constructors apply the same rule, which has one home
(`token_limit_violations`): a value validation refuses is refused again by `RateLimit::new` and
`TokenEndpointLimits::from_config` with a typed error that names the keys, and the node aborts its start on it before
it reads a secret. A zero is never read as the default, and no path builds a limiter with a zero emission interval.

**What a bucket is keyed by.** Two buckets, both at the configured rate, each checked as the spec says. The source
bucket is keyed by the source address: the connection's peer, unless the peer is in the listener's `trusted_proxies`,
and then the right-most `X-Forwarded-For` hop that is not a trusted proxy, an IPv4-mapped IPv6 address counting as its
IPv4 address. A client cannot choose it: the header of a peer that is not a trusted proxy is ignored, and a trusted
proxy appends the address it saw, which is the hop that is read. The client bucket is keyed by the `client_id` the
request claims, before any credential is checked (an assertion that claims none is keyed by the Client it maps to,
once authenticated). A caller cannot dodge the limit by changing the claimed id, because the source bucket still binds
it; it cannot dodge it by changing the source, which is not its to choose.

**The known cost.** Because the client bucket is spent before the credential is checked, a source can spend another
Client's bucket by claiming its id: at the steady rate of one source it keeps that Client from a token. The limit
that stops guessing a secret from many addresses is the same limit, and a bucket spent only after authentication
would give it up. The choice is kept and the cost is a row in `DEFERRED.md`.

**A request over a limit is answered** `429` with `{"error":"temporarily_unavailable"}` and `Retry-After` in whole
seconds rounded up, as RFC 6749 allows and the existing responses do; a refused request is not counted, so a request
at the instant the slot refills is admitted. The scenario pins the instant to the microsecond on the stand-still
clock.

**The reads of the wall clock.** The cancel authorisation and the registry pipeline's ownership rule read
`Clock::wall_now` of the clock they are given (the node's local clock, the system clock in `ostrel contract`). The
composition root's closures for tokens, the Admin API and the token endpoint read the node's clock as before. No
`SystemTime::now()` is left in the non-test code of `ostrel-core`, `ostrel-registry`, `ostrel` and `ostrel-auth`;
`ostrel-backend`'s system clock is the one place the host's wall clock is read.

**`/readyz`.** `Readiness` holds the node's clock. The Backend's answer is stamped and judged on its monotonic
reading (`Clock::monotonic_now`: the system clock backs it with the monotonic time since its origin, a clock that only
tests move reads its own time), never on `Clock::now`, which on the system clock follows a forward step of the host's
wall clock: a step of an hour must neither age a healthy Backend into a 503 nor freshen a quiet one. The window and
the cadence of the probe that stamps it are on one clock. The invariant: the probe interval (2 s) is shorter
than the freshness window (5 s), on one clock, so `/readyz` cannot turn to 503 between a move of the clock and the
next probe except for the instant the probe takes to run. A move smaller than the window keeps 200; a move past it
with the probe held gives 503; the probe released gives 200. The probe loop announces its wait as `backend-probe`.

## Consequences

An operator can tune the limit, and a scenario can pin its number and the instant a slot refills. The lock-out above
is accepted until the maintainer decides between the two costs. A node on the system clock judges `/readyz` on its monotonic reading, which a step of the host's wall clock does
not move, and on a
manual clock `/readyz` is judged by the clock a scenario moves: a move past the window is followed by a probe the
scenario can order on.

## Alternatives considered

- **Limiting the client bucket only after authentication.** Rejected: it lets a distributed guesser try a secret
  without a per-Client bound.
- **Keys named `token_endpoint.rate_limit`.** Rejected: `token_endpoint` is the URL of the endpoint, a string.
- **A rate in requests a minute.** Rejected: the spec states per second.
