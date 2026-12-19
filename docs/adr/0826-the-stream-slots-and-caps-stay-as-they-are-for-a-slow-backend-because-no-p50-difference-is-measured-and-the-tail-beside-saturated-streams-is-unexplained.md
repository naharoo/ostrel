# 0826. The stream slots and caps stay as they are for a slow Backend, because the wait behind saturated streams is bounded and measured

- Status: Accepted
- Date: 2026-12-19

## Context

[ADR 0247](0247-the-stream-frames-of-a-session-are-steps-keyed-by-the-attempt-with-slots-of-their-own.md) gives the stream frames of a Session slots of their own (`STREAM_STEPS_IN_FLIGHT` 4, `STREAM_FRAMES_PARKED` 32). The open question was whether a slow Backend lets saturated streams starve the other work of the Session. `--only slow-backend` (Redis, `--backend-latency-ms`, which puts a relay that keeps each chunk for the delay between the node and Redis) times a unary call and a one-item channel round trip with nothing beside them, then beside one and beside eight streams a Responder writes as fast as it is granted. 50 samples per run, three runs; median [min-max] over the runs.

## Measurement

| latency each way | row | alone | beside 1 stream | beside 8 streams |
|---|---|---|---|---|
| none | unary p50 ms | 1.294 [1.253-1.429] | 1.805 [1.669-1.958] | 3.510 [3.480-3.783] |
| none | channel round trip p50 ms | 1.114 [1.059-1.326] | 1.770 [1.765-1.986] | 4.457 [3.975-12.253] |
| 1 ms | unary p50 ms | 42.849 [41.128-61.707] | 56.183 [44.574-61.691] | 46.922 [44.521-62.984] |
| 1 ms | channel round trip p50 ms | 65.755 [65.037-85.955] | 90.120 [67.030-91.661] | 81.630 [72.874-163.349] |

With no latency, eight saturated streams make a call about 2.7 times and a channel round trip about 4 times as slow, the ranges not overlapping; neither waits without end. With 1 ms each way the rows are an order of magnitude slower on their own (the call takes about ten Backend round trips) and the ranges beside streams overlap those alone: no difference is shown. At 5 ms each way the call missed its deadline in the first run (`DEADLINE_EXCEEDED`) and nothing is reported for it. One 2 ms run before these (a single run, no spread) agrees in direction: unary 69.7, 72.9 and 77.6 ms alone, beside 1 and beside 8.

Not measured: the delay of a heartbeat or of a credit return behind saturated streams, and the unfairness of a parked write, as rows of their own.

## Decision

The slots and the caps stay as they are. The cost of the streams beside a call is bounded by the caps and is a share of the Session's work, not a stall, on the measurements above. A change would be argued from a row that shows a stall; none does. The row is deleted.

## Consequences

An operator who sees a Session's unary calls slow beside many streams has the benchmark to reproduce it. If a stall of heartbeats behind streams is ever suspected, the row to add is the one not measured here.
