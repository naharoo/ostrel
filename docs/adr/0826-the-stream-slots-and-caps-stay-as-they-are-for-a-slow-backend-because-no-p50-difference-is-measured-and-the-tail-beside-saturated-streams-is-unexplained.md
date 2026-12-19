# 0826. The stream slots and caps stay as they are for a slow Backend, because no p50 difference is measured and the tail beside saturated streams is unexplained

- Status: Accepted
- Date: 2026-12-19

## Context

[ADR 0247](0247-the-stream-frames-of-a-session-are-steps-keyed-by-the-attempt-with-slots-of-their-own.md) gives the stream frames of a Session slots of their own (`STREAM_STEPS_IN_FLIGHT` 4, `STREAM_FRAMES_PARKED` 32). The open question was whether a slow Backend lets saturated streams starve the other work of the Session. `--only slow-backend` (Redis, `--backend-latency-ms`, which puts a relay that keeps each chunk for the delay between the node and Redis) times a unary call and a one-item channel round trip with nothing beside them, then beside one and beside eight streams a Responder writes as fast as it is granted. 50 samples per run, three runs; median [min-max] over the runs.

## Measurement

With 50 samples a run, the p99 of a run is its slowest sample.

| latency each way | row | alone p50 / p99 ms | beside 1 stream p50 / p99 ms | beside 8 streams p50 / p99 ms |
|---|---|---|---|---|
| none | unary | 1.294 [1.253-1.429] / 2.159 [2.053-3.048] | 1.805 [1.669-1.958] / 3.085 [2.814-3.191] | 3.510 [3.480-3.783] / 4.928 [4.847-5.115] |
| none | channel round trip | 1.114 [1.059-1.326] / 2.084 [1.932-2.818] | 1.770 [1.765-1.986] / 3.105 [2.833-3.128] | 4.457 [3.975-12.253] / 6.586 [5.624-55.618] |
| 1 ms | unary | 42.849 [41.128-61.707] / 55.062 [55.041-77.989] | 56.183 [44.574-61.691] / 79.515 [59.882-83.725] | 46.922 [44.521-62.984] / 57.958 [57.424-84.429] |
| 1 ms | channel round trip | 65.755 [65.037-85.955] / 103.476 [96.242-129.033] | 90.120 [67.030-91.661] / 135.225 [105.695-137.834] | 81.630 [72.874-163.349] / 446.031 [110.854-2842.495] |

With no latency, eight saturated streams make a call about 2.7 times and a channel round trip about 4 times as slow at
the p50, the ranges not overlapping; the slowest sample of any row is 55.6 ms, a channel round trip beside eight
streams in one run. With 1 ms each way the rows are an order of magnitude slower on their own (the call takes about
ten Backend round trips) and the p50 ranges beside streams overlap those alone: no difference is shown at the p50. The
tail is another matter: beside eight streams the channel round trip's slowest sample is 446 ms in the median run and
2.84 s in the worst, against 103 ms alone; that run is slow throughout (p50 163 ms) and its eight streams delivered
6 921 items in 28 s where the other two delivered 1 719 and 2 515 in 6 and 12 s. Every sample ended, none past its
deadline. What makes that run's tail is not explained by these runs. At 5 ms each way the call missed its deadline in
the first run (`DEADLINE_EXCEEDED`) and nothing is reported for it. One 2 ms run before these (a single run, no
spread) agrees in direction: unary 69.7, 72.9 and 77.6 ms alone, beside 1 and beside 8.

Not measured: the delay of a heartbeat or of a credit return behind saturated streams, and the unfairness of a parked write, as rows of their own.

## Decision

The slots and the caps stay as they are. At the p50 the streams beside a call cost a bounded share of the Session's
work, and no row shows a difference that a change of the slots or caps would answer. The tail is not shown to be
bounded the same way: with 1 ms each way, a channel round trip beside eight saturated streams waited up to 2.84 s in
one run of three, and these runs do not say whether the slots, the caps, the relay or the rig made that wait. No change
is built on an unexplained tail, because nothing measured says which change would shorten it; the stance is that a
Session's work beside saturated streams on a slow Backend may wait seconds in the tail, and the row is deleted on that
stance.

## Consequences

An operator who sees a Session's work slow beside many streams has the benchmark to reproduce it, the tail included
(`--only slow-backend --backend-latency-ms 1`, the channel round trip beside eight streams). If a stall of heartbeats
or of credit returns behind streams is ever suspected, the rows to add are the ones not measured here.
