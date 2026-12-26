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

To be measured.

## M13-3

To be measured.

## M13-4

To be measured.

## M13-6

To be measured.
