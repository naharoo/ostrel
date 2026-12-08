# 0145. A caller that lists `progress` is sent the latest report of its call, at most one a second on every stream of it

- Status: Accepted
- Date: 2026-12-07

## Context

A responder's report is stored on the call record as the call's latest progress; a caller that lists the `progress` capability is to be sent it as a `Progress` frame, "at most once per second per call" ([§18.7](../spec/18-responders.md), [§23.2](../spec/23-edge-grpc.md)). The spec does not say which report a party is owed when it joins mid-call, what distinguishes two reports, whose clock times the second, what a Broadcast reports, or what a retry's report is. The record keeps one report per call and its time (`at`) is not stamped by the responder side today, so two reports of equal content cannot be told apart by the record.

## Decision

- The party is sent what the call's record holds at the read of each of its wakes, the same read the wake already makes: no Backend read is added for progress. A stream is read by the read its frames need and no other: one that is sent progress alone, Broadcast or not, by the one read of the call that carries the report; one that is sent branches, with or without progress, by the read of the call and, for a Broadcast, the read of its branches before it; one that is sent neither, by the plain poll.
- A report is new when its percent, its message or its time differs from the one this stream last sent. A party joining mid-call is sent the latest report once, then each new one. A report of equal content is not sent again.
- A Broadcast has the one latest report its record holds, whichever branch reported it. A retry's first report is sent as the record holds it: a percent lower than the one before is sent.
- The record's report is sent while the call has no answer for the party, whatever the call is doing: an attempt that is stopping without an answer for the party (a progress or attempt timeout, or the call deadline for a party that waits past it) still shows its last report. A cancel answers every party at once, so no report follows it. The report of an attempt a retry replaced stays on the record until the new attempt reports: a stream already sent it is not sent it again, a stream that starts then is sent it once, and the new attempt's first report is sent whatever its percent.
- Nothing is sent from a wake that ends in an answer, a give-up or a refusal, and nothing after `Final`. A frame is marked sent only once it was sent; a failed send ends the stream.
- A caller that does not list `progress` is sent none.
- The limit is one frame per `PROGRESS_WINDOW` (one second) of Backend time, per stream, counted from the read that sent the last frame; the node's clock port measures it. It is per stream, not per call: each party's stream carries its own window, so parties do not delay one another.

## Consequences

- The record's `at` is unset: the responder side of the edge could stamp it with Backend time so that two equal reports are distinguishable. Until then an unchanged percent and message is no news (a row in `docs/DEFERRED.md`).
