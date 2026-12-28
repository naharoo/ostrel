# 1540. The bench runs the Backend on N shard containers, reads them summed, and names the busiest component of each window

- Status: Accepted
- Date: 2026-12-29

## Context

The sweep of the shard count needs the local rig to start the Backend on several Redis servers, and the scaling curve needs more than a rate: a rate that does not grow with the shards is read right only when it says whether the node or the shard engine's single thread was the limit. The rig has 8 CPUs: the node takes two by affinity and the load generator six, so four shards of the baseline's 2 vCPU cannot run uncontended.

## Decision

`--shards <n>` (default 1; zero and more than the 1024 slots are refused) starts `n` Valkey containers, each held to the size of the baseline's Redis (2 vCPU, 3 GiB), and lists them in order in `backend.redis.shards`, the first by `OSTREL_E2E_REDIS_URL` and each further one by `OSTREL_E2E_REDIS_URL_<position>`. `--shard-vcpus <n>` sets the vCPUs each shard may use instead; it is how a run too large for the box says so, and the header prints each shard's cgroup. Both flags belong to a run on Redis alone (`--shards 1` is taken anywhere) and are refused in a remote run, whose shards are the ones its nodes were deployed with. The command counters of the shards are summed command by command. Beside each in-flight row the harness prints a `saturation` line: the node's CPU as a share of its two CPUs, each shard's server CPU as a share of the one CPU its engine thread is, and the busiest component, the node on a tie.

The sweep judges the gates at N=1 and N=2 at full shard size. N=4 runs with `--shard-vcpus 1` and gives the shape of the curve and ratios only; the record says so beside every N=4 figure.

## Consequences

A run of several shards does not read one call's entries (`decomposition`, the stream and field reads of a single call): they need to know which shard holds the call, and are refused. The remote rig reads the first shard alone. The absolute figures of the full-size sweep come from the AWS run.
