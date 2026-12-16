# 0561. The pub/sub PING, the generation guard and the drain's abandoned pass are tested for what each rule says, the open bounds wait through wait_on, and an aborted reaper pass starts no Backend call

- Status: Accepted. Amends [0526](0526-a-pass-the-drain-gave-up-on-is-aborted-and-awaited-before-the-nodes-lease-is-given-up.md), [0553](0553-a-redis-command-that-gave-up-waiting-replaces-its-connection-and-a-pub-sub-connection-that-stops-answering-is-reopened-so-a-node-leaves-a-primary-that-went-silent.md)
- Date: 2026-12-16

## Context

The last review of the fix rounds named four weak or missing tests and one wording: nothing showed that a healthy pub/sub connection survives its `PING`s ([0553](0553-a-redis-command-that-gave-up-waiting-replaces-its-connection-and-a-pub-sub-connection-that-stops-answering-is-reopened-so-a-node-leaves-a-primary-that-went-silent.md)); nothing showed that `query` discards with the generation it was lent rather than the slot's current one; the negative of the drain's abandoned reaper pass was read after at most a thousand `yield_now`s, a count and not an order; and two hand copies of `ostrel_backend::wait_on` stood in the open bounds of a call watch and of a queue subscription. [0526](0526-a-pass-the-drain-gave-up-on-is-aborted-and-awaited-before-the-nodes-lease-is-given-up.md) says an aborted pass "makes no Backend call after the drain moved on", which the process guarantees and the server does not.

## Decision

- A test holds a healthy Redis, a pub/sub connection whose command timeout is one no delay reaches, and runs the `PING` loop of that connection at a 20 ms interval. It waits until the server has counted four `PING`s from it and reads that the loop did not find it silent, and that a published message is still delivered. The interval and the reply timeout are separate here so that no scheduling delay can make a healthy reply late. A paused clock is not used: its timers advance while a reply is in flight.
- A test lends two connections of one slot, times out a command on the first so the slot is replaced, then times out a command on the second, which is the one lent before the replacement: the connection that replaced it is kept. A `query` that discarded the slot's current generation fails it.
- The drain's negative is read after a condition: the held pass was either dropped at its hold (an aborted task drops its call, counted by `Hold::abandoned` of the conformance faults) or, once released, made a Backend call. Either is awaited with a bound; then the calls are counted. A drain that does not abort the pass fails it by the call.
- The open bound of a call watch and of a queue subscription wait through `ostrel_backend::wait_on`; `ostrel-core` may depend on `ostrel-backend`, and the behaviour is the one it had (the same match on `instant_after`).
- ADR 0526's sentence reads: an aborted pass starts no Backend call after the drain moved on. A script a pass had already written to a connection when its task was aborted still runs on the server, and may run after the node's leave, which goes out on another connection and is ordered with it by nothing. That is harmless by design: the handlers are claim-guarded and repeatable, and the claim ttl brings back an entry an abort left.

## Consequences

The three tests fail under the mutation that deletes their rule, each seen to. The conformance `Hold` counts a call dropped while it waited, which any later test may read.
