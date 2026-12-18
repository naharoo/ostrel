# 0627. The bounds of a client are settings, and a first rpc a node does not answer is bounded

- Status: Accepted. Amends [0539](0539-every-channel-has-a-connect-timeout-and-one-attempt-to-re-attach-or-to-open-a-session-has-a-bound-of-its-own.md), [0540](0540-an-attempt-nobody-answered-gives-the-connection-up-and-the-next-one-connects-anew.md) and [0548](0548-a-responders-attempt-to-open-a-session-is-given-up-after-two-seconds-then-four-eight-and-ten-because-a-connection-nobody-answers-never-recovers-by-waiting.md)
- Date: 2026-12-17

## Context

The SDK waited for a node by constants: 10 s to connect, 10 s for an attempt to re-attach or to open a Session, 2 s for the first attempt to open a Session. A `Cancel`, a `GetCall` and a first `Invoke` on a connection a node accepted and never answered had no bound: a call without a timeout waited for ever.

## Decision

- **Settings.** `Bounds` (in `Config` and `Settings`) holds the connect bound (10 s), the attempt bound (10 s), the start (2 s) and cap (10 s) of the attempts to open a Session, and the decoding limit ([ADR 0628](0628-the-sdk-decodes-messages-up-to-a-limit-the-client-sets-32-mib-by-default.md)). The defaults are the old constants and a test pins them.
- **Decision 38.** A first `Invoke` is given up when no answer came within the attempt bound, or the call's own timeout if that is shorter, and its connection is given up with it: an unkeyed call ends `UNAVAILABLE` with `executed: UNKNOWN`, a keyed one is submitted again. A `Cancel` and a `GetCall` are asked again on a fresh connection, three askings in all, then end `UNAVAILABLE`; both are safe to repeat. The token is fetched before the bound starts, so a slow token endpoint is not taken for a silent node.
- **A keyed resubmission takes a fresh connection** after any break (the one a silent bound gave up already is not given up twice).

## Consequences

A node that takes more than the attempt bound to answer an `Invoke` (a long admission) is given up and, for a keyed call, submitted again, which attaches to the call it may have admitted. A call whose timeout is shorter than the bound ends at its deadline, as before. Tests that measured the window of resubmission with answers delayed past 10 s now run on clients whose attempt bound is an hour.

## Amendment (2026-12-17)

The attempt bound is counted from the moment the rpc has a connection to be sent on, not from the moment it starts: a dial, and a wait behind another request's dial, is the connection attempt's to bound, and one that runs out ends the request as never written, which a keyed or unkeyed call is submitted again after on a fresh connection. A token the gateway refused is renewed outside the bound, and the asking is made again within a bound of its own; so the token is fetched outside the bound for the first token and for a renewal alike. The connection an attempt that was never answered gives up is the one the attempt was sent on: a connection made since is kept. Requests that wait for a dial that fails take its failure and do not dial again, so that they wait one connect bound between them. The silence of a node is a variant of its own (`NoNodeAnswered`), never a message a node could repeat.

Every give-up of the shared connection names the connection that failed (2026-12-17): the bound of an attempt, of a re-attach and of the opening of a Session read it from the rpc that ran out (`Gateway::timed`), and a call whose stream broke gives up the connection the stream was opened on. The one case that names none is an rpc refused before any connection was held, which gives up the connection that is held, as before.
