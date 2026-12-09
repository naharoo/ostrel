# 0188. The benchmark harness limits each node to two CPUs, repeats every benchmark and measures connections

- Status: Accepted
- Date: 2026-12-09

## Context

[ADR 0182](0182-the-benchmark-harness-is-a-binary-that-drives-real-nodes-and-prints-a-table.md) limits the Redis of a run to 2 CPUs and 3 GiB, and leaves the nodes unlimited. The targets of [ADR 0028](0028-performance-targets.md) are per node of 2 vCPU, and the numbers of M2 were single runs, so two runs could not be compared and nothing could be said against a target. The third target, 20,000 connections per node, had no measurement.

## Decision

- **Each node is limited to 2 CPUs by CPU affinity.** The nodes are processes the harness starts inside the build container, where no cgroup of their own can be created; affinity needs no privilege, applies on a hosted Linux runner as in the container, and is read back from the process. The harness applies it with `taskset -a` (every thread of the node) and confirms it by reading `Cpus_allowed_list` of every thread of the running node from `/proc`, once after the node is ready and again after each run. A node whose limit cannot be applied or confirmed gets no number: its benchmark is reported as not measured with the exact error.
- **The CPUs are planned from what the harness may use.** Nodes do not share CPUs with each other, nor with the load generator, where the machine has enough; the load generator is moved onto the CPUs left over. Where the machine has no CPU left over the load generator shares the nodes' CPUs, and where it has fewer than the nodes need together the nodes share; both are said in the header of the table and neither fails the run. A machine with fewer CPUs than one node needs is refused.
- **Every benchmark runs `--runs` times (default 5), each on a rig of its own, and the table prints the median and the minimum and maximum of the runs** for every number. The median of an even number of runs is the mean of the two middle values.
- **A connections benchmark** (`--connections`, default 20,000) opens connections to one node in steps of 1,000, each connection holding one call open, until the count asked for or the first refusal. It reports how many were held and the node's resident memory at that count, and tells what bounded it: the file descriptors or the local ports of the harness, the machine's table of open files, the node process's own open-file limit, or a refusal of the node. It asserts no number. It runs once on each Backend whatever `--runs` says, because it measures a capacity, not a latency with a spread, and the table says so.
- **The connections share one access token.** An SDK `Client` fetches its own token and shares one connection when cloned, and the token endpoint answers 429 above 20 requests a second for one client id and one source address, so one `Client` per connection would measure the token endpoint. The benchmark uses the harness's raw gateway client (`RawClient`), which takes a token: it fetches one token once and opens every connection with it, each on a channel of its own. This was chosen over spreading the connections over several client identities, which does not help against the limit per source address (every connection comes from loopback), and over pacing the opens, which would put hours of sleeping into a run and measure the endpoint. The cost is that the connections speak the protocol through the raw client and not through the SDK's call path; for a held call that is one header frame and the `Accepted` frame.
- **A decomposition** (`--only decomposition`, on Redis only) says where the time of unary calls goes, once with one call in flight and once with 64, and runs once whatever `--runs` says: it is a cost told per call, not a latency, and two invocations are compared by their lines. For each window it reads, from the node's `/proc/<pid>/stat` and the stat of each of its threads and from Redis's `INFO` (`cpu`, `commandstats`, `stats`), what was used between the first call and the last, and tells per call the node's user and system CPU against its two CPUs, the CPU of Redis, each command Redis ran with its server time (commands a script runs are counted beside the `evalsha` that ran them, whose time includes theirs), the network reads Redis took in, and the node's CPU by thread name. The readings are taken at the edges of the window within the time of one `INFO` round trip. It names no script, because Redis's counters do not. A sampling profile is not part of it: the build container has no profiler and cannot be given one.
- The limit of Redis is as before. The Redis container runs beside the harness and is not placed by it.

## Consequences

- Two runs can be compared by their medians and spreads.
- The harness reads `/proc` and runs `taskset`: it runs on Linux only, which is where `just bench` runs.
- Affinity limits which CPUs the node uses, not the time it may use on them; a node limited to 2 CPUs cannot use more than 2 CPUs of time.
- ADR 0182's statement that the harness limits only Redis is amended.

## Alternatives considered

- A cgroup (`cpu.max`) per node: needs the cgroup filesystem writable in the build container and on the runner, which neither guarantees.
- Running each node in a container as Redis is: changes what the harness starts and its binary path handling for a limit affinity gives equally.
