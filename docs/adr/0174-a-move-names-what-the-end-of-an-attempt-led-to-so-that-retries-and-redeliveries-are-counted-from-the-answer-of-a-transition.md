# 0174. A move names what the end of an attempt led to, so that retries and redeliveries are counted from the answer of a transition

- Status: Accepted. Amends [0172](0172-a-move-names-whose-call-it-was-so-that-metrics-are-counted-from-the-answer-of-a-transition.md)
- Date: 2026-12-08

## Context

`ostrel_retries_total` and `ostrel_redeliveries_total` of [§28.3](../spec/28-observability.md) count a retry and a redelivery once each. A unicast call's move shows both through its state (`BACKOFF` after a retry, `QUEUED` after a redelivery), but the call state of a Broadcast stays `RUNNING` while one of its branches retries or redelivers, and an attempt stopped for a retry stays live: no state change names either. Reading the call back would count a replay again and lose the count of a node that dies between the transition and the read ([ADR 0172](0172-a-move-names-whose-call-it-was-so-that-metrics-are-counted-from-the-answer-of-a-transition.md)). A retry also needs no attempt that a responder claimed: a pre-claim outcome (`NO_RESPONDERS`, `OVERLOADED`) retried at dispatch time, queue expiry or wait expiry moves no attempt, so the fact cannot be a field of an attempt's move.

## Decision

The maintainer's decision of ADR 0172 stands: the answer carries what a node counts from. `CallMove` carries `continuation`, which names what the end of an attempt led to in this transition, at most one per transition:

- `Nothing`: no further attempt was scheduled.
- `Retry { outcome }`: the branch backs off for another attempt (`Next::RetryAt`, `Next::StopAndRetryAt`); `outcome` is the outcome of the attempt retried, which is the attempt's own outcome when it ended, the outcome a failing party decided when no responder claimed it, and for an attempt stopped for a retry the outcome of its timer (`DEADLINE_EXCEEDED` for the attempt timeout, `RESPONDER_FAILED` for the progress timeout).
- `Redelivery { group }`: the invocation was queued again (`Next::Redeliver`) in `group`, the group the attempt was claimed in.

The adapters fill it from the continuation they applied, in the same atomic step, and decide nothing: the memory adapter records the latest retry or redelivery of a call and names it when the step moved the count of retries or of redeliveries; the Redis scripts set it where they count them and reply with it as the ninth field of a move. An answer to a `complete` sent again names the continuation of the first answer, which the adapters keep with the accepted result; every other replay names `Nothing`, and a node counts nothing from a replay. The late result of an attempt that was stopped for a retry names `Nothing`: its own end led to nothing.

§28.3 leaves two labels open, read as [SD]: the `outcome` of `ostrel_retries_total` is the outcome code of the attempt retried, and the `group` of `ostrel_redeliveries_total` is the group the redelivered attempt was claimed in.

Conformance F250 (unicast) and F251 (a branch of a Broadcast) pin it on the memory and Redis adapters: a result with a retry and with a redelivery and each sent again, an attempt lost with a retry, a redelivery and an end, a queue expiry no responder claimed, an attempt stopped for a retry with its late result, and the branches of a Broadcast.

## Consequences

A node counts retries and redeliveries from the answer alone. The Redis reply of every move gains a field; the scripts and the adapter that decodes them are one build, and a node runs only the scripts of its own build, so nodes of consecutive builds on one Backend each read their own replies. The layout version does not change: what the build writes beside the earlier state is additive, and the earlier build reads none of it.

State written by an earlier build is never refused. A result accepted by it carries no continuation, and its replay names `Nothing`: a node counts nothing from it, an under-count of one retry or redelivery at most, never an error. A call or attempt it wrote and this build moves has its continuation worked out by the transition, which reads only fields the earlier build wrote.

## Alternatives considered

A field of `AttemptMove`: rejected, a retry of an attempt no responder claimed has no attempt in its move.

Counting from the call state: rejected, a Broadcast branch's retry and an attempt stopped for a retry do not change it.
