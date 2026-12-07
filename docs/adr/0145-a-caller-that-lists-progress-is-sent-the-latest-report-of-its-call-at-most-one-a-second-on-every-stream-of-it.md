# 0145. A caller that lists `progress` is sent the latest report of its call, at most one a second on every stream of it

- Status: Accepted
- Date: 2026-12-07

## Context

A responder's report is stored on the call record as the call's latest progress; a caller that lists the `progress` capability is to be sent it as a `Progress` frame, "at most once per second per call" ([§18.7](../spec/18-responders.md), [§23.2](../spec/23-edge-grpc.md)). The spec does not say which report a party is owed when it joins mid-call, what distinguishes two reports, whose clock times the second, what a Broadcast reports, or what a retry's report is. The record keeps one report per call and its time (`at`) is not stamped by the responder side today, so two reports of equal content cannot be told apart by the record.

## Decision

- The party is sent what the call's record holds at the read of each of its wakes, the same read the wake already makes: no Backend read is added for any call, and a Broadcast wake costs the read of its branches as before.
- A report is new when its percent, its message or its time differs from the one this stream last sent. A party joining mid-call is sent the latest report once, then each new one. A report of equal content is not sent again.
- A Broadcast has the one latest report its record holds, whichever branch reported it. A retry's first report is sent as the record holds it: a percent lower than the one before is sent.
- Nothing is sent from a wake that ends in an answer, a give-up or a refusal, and nothing after `Final`. A frame is marked sent only once it was sent; a failed send ends the stream.
- A caller that does not list `progress` is sent none and is read by the plain poll.
- The limit is one frame per `PROGRESS_WINDOW` (one second) of Backend time, per stream, counted from the read that sent the last frame; the node's clock port measures it. It is per stream, not per call: each party's stream carries its own window, so parties do not delay one another.

## Consequences

- The record's `at` is unset: the responder side of the edge could stamp it with Backend time so that two equal reports are distinguishable. Until then an unchanged percent and message is no news (a row in `docs/DEFERRED.md`).
- A caller that declines `broadcast` and lists `progress` costs a Broadcast wake the read of its branches, whose frames are dropped.
