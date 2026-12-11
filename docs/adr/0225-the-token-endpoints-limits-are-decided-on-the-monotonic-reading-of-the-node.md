# 0225. The token endpoint's limits are decided on the monotonic reading of the node

- Status: Accepted. Amends [0224](0224-the-token-endpoints-limits-are-configured-by-two-keys-and-bucketed-by-source-address-and-claimed-client-id.md)
- Date: 2026-12-11

## Context

[0224](0224-the-token-endpoints-limits-are-configured-by-two-keys-and-bucketed-by-source-address-and-claimed-client-id.md) says the composition root's closure for the token endpoint reads the node's wall time, as it does for tokens. The limiter keeps the latest reading it has seen and never decides at an earlier one, so that its arrivals are in time order. Fed the wall time, a step back of the host's clock by D holds it at the old latest reading: a spent bucket refills nothing for D, and a Client whose token expired is refused its renewal for as long as the step was long. A step forward would refill every bucket at once. The wall time is what a token's lifetime is made of, which the limits have no use for: they only compare a reading with an earlier reading of the same clock.

## Decision

- **The limits are decided at the node's monotonic reading** (`Clock::monotonic_now` of the node's local clock), which no step of the host's wall clock moves. `ostrel-auth` still takes a time as a `SystemTime` and does not depend on the Backend crate: the composition root hands the reading over as the span since the epoch, and the limiter only ever subtracts two of them.
- **Tokens stay on the wall time.** A token's issue time and expiry, the signature checks and the federation checks read the wall time as before; `issue_token_on` and the routes' `limited_at` carry the two readings apart, and `issue_token` reads both from one time, as the tests of the limits do.
- **A node on an injected clock is unchanged.** A clock that only moves when it is moved reads its own time as its monotonic reading, so a scenario that pins the refill instant to the microsecond on the stand-still clock reads the same instant.

## Consequences

- A host that steps its wall clock back neither stops the refill of the token buckets nor refuses a renewal for the length of the step; a step forward does not refill them.
- The rate of the limits is a rate in the node's own elapsed time, which is what a rate is.
- The rest of [0224](0224-the-token-endpoints-limits-are-configured-by-two-keys-and-bucketed-by-source-address-and-claimed-client-id.md) stands, including that the other composition root closures read the node's wall time as before.
