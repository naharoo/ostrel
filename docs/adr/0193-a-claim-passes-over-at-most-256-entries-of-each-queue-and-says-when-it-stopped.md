# 0193. A claim passes over at most 256 entries of each queue and says when it stopped

- Status: Accepted
- Date: 2026-12-09

## Context

A claim read, inside one Redis script or one memory lock, every queued invocation it skipped (a full group, an avoided Session, a group it may not claim for), about 5 µs each on Redis: 54 ms behind 10 000, during which Redis serves no node. The maintainer decided that a claim skips a fixed number and keeps a cursor ([§19.3](../spec/19-backend-abstraction.md), [ADR 0107](0107-group-concurrency-is-a-set-of-running-attempts-counted-at-the-claim.md)).

## Decision

`ostrel_backend::CLAIM_PASS_BOUND` is 256 [SD]. A claim passes over at most that many entries of **each queue** it reads (an op's queue of the registration's group, and the op's unassigned queue). An entry the claim takes is never counted; an entry it skips, or finds stale and deletes, is. The entry that would be the 257th passed over is left unread and the claim says it stopped. The bound is per queue and not per claim because a bound shared by the claim lets the first op in the registration's list spend it every time: with permanent junk in one op, another op is never read. A script is then bounded by the queues of one registration times 257 reads.

`claim_invocations` answers `Claimed { invocations, stopped_at_bound }`; `Claimed` derefs to its invocations. `stopped_at_bound` is true when some queue stopped at the bound, and means more may be claimable, never that more is. Taking, `group_max_in_flight` counted at the claim, avoided Sessions, the oldest-first rounds across ops and the order of one claim's invocations are unchanged while no queue reaches the bound. A claim replayed by its claim id returns the same `Claimed`, flag included.

## Consequences

A takeable invocation behind 600 skipped ones is reached by three claims instead of one long script. A node that ignores the flag still works and finds the invocation on a later wake. The reply of the Redis `claim` script and its replay record gain the flag; the argument list gains the bound.
