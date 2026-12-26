# Benchmarks of the December 2026 optimisation

The measurement record of [M13](../milestones/M13.md): the baseline on `master`, then a section from each package that claims to move a row. Every row a package claims to move is given as median and range of five runs, with the commit it was measured on. The numbers are indicative and nothing asserts them.

## The method

`just bench` on the local rig, `ostrel` built with its `profiling` feature in the release profile, on the dedicated Linux benchmark box of [m12](m12.md): a Hetzner machine with 8 dedicated vCPUs (x86_64) and 30 GB of RAM, native Linux Docker, nothing else running on it. Inside the dev container: the nodes on CPUs 0 and 1 by affinity, the load generator on CPUs 2 to 7, no CPU shared; the open-files limit raised to 524288.

The Backend is `valkey/valkey:8.0-alpine`, the engine of the AWS bench environment, held to 2 vCPUs and 3 GiB by its cgroup. The run's output states the engine and its version (`backend engine: ...`, from `INFO server`) and the cgroup limits (`redis cgroup (cpu.max, memory.max): ...`), and this record copies both lines. The test suite stays on the oldest supported servers (Redis 7.0 and Valkey 7.2); only the benchmarks run on Valkey 8.0, so the Redis 7.0 figures of [m12](m12.md) are not the baseline of this record.

Five runs of every benchmark, each on a rig of its own; a number is `median [min-max]` over the runs. `connections` is measured once, as a capacity and not a latency. One standard decides every comparison, M7's as [m12](m12.md) states it: a difference is a **result** only when the pooled ranges of the two sides do not overlap *and* the medians differ by more than the noise floor, taken as 10 % on this rig; anything else is **no difference shown**.

What the baseline tells besides the rows of the table:

- per unary row: the Backend's CPU, commands and scripts per call (`valkey per call over <row>`), and the node's CPU per call (`node CPU per call over <row>`). The Backend's figures divide the counters of the whole server over the row's window by its calls: they are server-wide, the nodes' background loops included, and not one call's own cost;
- beside each unary row: `unary added latency, N in flight`, the call's time less the time its handler ran as the Responder reports it;
- `claim-cost`: the commands, scripts and script time of one claim with 0, 1 000 and 10 000 attempts of an unlimited op running in the claimer's group; each claim's window must hold exactly one script, and each measured claim ends before the next, so a row runs with exactly its count. Both this and `members-share` read the counters of the whole server, so they run on the local rig only: the remote rig refuses them;
- `members-share`: the share of the `members` script in the scripts of an admission with 60 Responders on the op.

## Baseline (M13-0)

To be measured on `master` with the tools of M13-0.

## M13-1

To be measured.

## M13-2

The spike of [ADR 1410](../adr/1410-each-redis-script-carries-only-the-shared-library-declarations-it-reaches-and-redis-functions-are-not-adopted.md): a micro-measurement of single scripts on one connection, **not the bench**. Engine: `valkey/valkey:8.0-alpine` in a container of the spike's own on the benchmark box, nothing else of the spike running; 3 000 sequential calls per figure, the time per call read from `INFO commandstats` (`usec_per_call` of `cmdstat_evalsha` or `cmdstat_fcall`, the commands the script issues included); `median [min-max]` in µs per call. The runs are not on a rig of their own, so the ranges are wide.

Options, three runs, measured on `888d9990c` with an uncommitted prototype of each:

| Script | Today | Trimmed | Functions |
|---|---|---|---|
| `now` | 31.1 [28.3-39.4] | 4.5 [2.9-5.4] | 4.8 [3.3-7.0] |
| `admit` | 72.1 [57.6-76.7] | 58.0 [46.1-65.0] | 37.3 [36.5-52.9] |
| `node_heartbeat` | 39.7 [36.4-48.5] | 19.4 [19.1-23.5] | 12.5 [12.4-18.0] |
| `nodes` | 38.5 [37.2-54.2] | 28.2 [17.6-29.2] | 17.9 [11.4-18.1] |
| `call_status` | 46.3 [44.2-53.7] | 25.8 [25.8-29.9] | 20.5 [18.1-29.9] |
| `wait` | 84.0 [69.7-88.4] | 44.4 [41.8-62.1] | 32.4 [32.1-49.1] |

Trimmed less Functions: a mean of 9.2 µs over the six medians, so Functions do not clear the 10 µs bar and trimming is built.

The built option, six runs, on `aa8f69b29` (the saving is the median of the per-run differences):

| Script | Today | Built | Saving |
|---|---|---|---|
| `now` | 41.4 [32.8-65.9] | 5.0 [3.3-12.9] | 36.4 [29.5-53.0] |
| `admit` | 79.1 [63.3-146.8] | 70.0 [49.9-114.1] | 14.0 [-4.2-46.3] |
| `node_heartbeat` | 53.1 [34.1-87.1] | 28.0 [19.9-56.4] | 22.2 [14.2-30.8] |
| `nodes` | 58.9 [40.2-82.7] | 22.8 [17.6-46.7] | 32.8 [20.0-40.3] |
| `call_status` | 55.1 [45.6-102.1] | 35.4 [26.6-49.1] | 22.7 [15.6-58.3] |
| `wait` | 83.3 [64.7-115.7] | 54.8 [44.1-101.5] | 20.9 [8.3-37.3] |

The plan's target, at least 15 µs less per call for `now` and for `admit`: met for `now`, **missed for `admit`** (a median saving of 14.0 µs, one run of six showing none). The bench rows of the package are measured once, on the tip, by the orchestrator.

## M13-3

To be measured.

## M13-4

To be measured.

## M13-6

To be measured.
