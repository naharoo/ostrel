# 0811. An invocation whose avoided Session ends while its other candidates have no credit waits for the next wake or the poll

- Status: Accepted
- Date: 2026-12-19

## Context

The wake is chained, held for `WAKE_HOLD`, subscribed per channel and reopened by the node itself; a feed belongs to its enrollment; the watch reads the one wake the hub gives it; the Session loop takes a ready wake before a ready grant and a wake behind a booked grant claims with every credit (`a_wake_and_a_grant_that_are_ready_together_are_taken_in_that_order_the_wake_first` and `a_wake_that_follows_a_grant_the_session_booked_claims_with_every_credit` in `ostrel-edge-grpc`); and three end-to-end scenarios of `m8_chained_wakes` hold a registration's claim open and show the three interleavings the chain exists for. What is left is one case: an invocation that avoids a Session, whose avoiding ends while its only other candidates have no credits, waits for the next wake or the poll, because no wake follows the end of an avoiding. The claim reports only an avoided Session as passed over (a targeted call is queued in one group's queue, which every registration of the group reads alike).

## Decision

- The case is accepted. The avoiding of a Session lasts a second (`avoid_session`, [§19](../spec/19-backend-abstraction.md)) and the poll is the guarantee of rule R3 ([§3](../spec/03-architecture.md)): the invocation is claimed at the next claim tick (`housekeeping.poll_interval`, 1 s by default, [§7](../spec/07-configuration.md)) at the latest. Nothing is lost, and no call waits past a tick it would not wait past in any other interleaving.
- A wake at the end of an avoiding would need a timer per avoided invocation or an index of them; it is not built because the poll already bounds the wait.
- The row is deleted.

## Consequences

A queued call may wait one claim tick (a second by default) in that interleaving. No guarantee is weakened: the call is still claimed, by the poll.
