# 1202. The benchmark bodies run on a crate-internal Rig trait, and the remote rig refuses at the command line what it cannot honour

- Status: Accepted. Amended by [1324](1324-the-bench-rig-labels-each-postgres-row-by-what-it-measured-and-tells-the-poll-of-a-pooled-one.md)
- Date: 2026-12-22

## Context

[M11](https://github.com/naharoo/ostrel/blob/76bd2d6a4/docs/milestones/M11.md) (decision 2) puts a remote rig inside `ostrel-bench`, behind one internal interface shared with the local rig, so that every benchmark body is shared and a figure from AWS is comparable with the records. The glossary defines [Rig](../GLOSSARY.md), Local rig and Remote rig. Until now `Rig` was one struct that started one node and read its process from `/proc`. Decision 35 says the remote rig starts no node, no Redis and no container and reads no process; decision 39 lists what it refuses.

## Decision

1. `Rig` is a trait private to the `ostrel-bench` binary (`pub(crate)`), not a port: it is not one of the three seams of the architecture rules (`Backend`, `Clock`, `KeyProvider`) and no other crate sees it. The benchmark bodies that need nothing a local process alone gives (`unary`, `storm`, `http`, `streams`, `slow-backend`'s bodies) are generic over it. `LocalRig` is the rig that starts one node on Redis or the memory Backend, as before. A reading a rig cannot take answers `None`, and the benchmark prints that it was not read; it never prints a zero.
2. The readings that need a node's process (`/proc/<pid>/stat`, `status`) live on `NodeProcess`, whose constructor is private to the `rig` module. `Rig::process` answers `Some` only on a rig that started the node. A rig that did not start it has no way to make one, which is how "reads no process of a node" holds by construction and not by a promise. `connections` and `decomposition` read limits, file descriptors and threads of the node and stay on `LocalRig`; the remote `connections` has a body of its own ([ADR 1204](1204-the-remote-rig-reads-the-version-and-connections-of-each-node-and-the-backends-info-and-fails-a-row-it-cannot-read-and-reports-a-disagreement.md)).
3. The remote rig is asked for by the first argument `remote`. Every refusal of decision 39 is made while the command line is read, which is a pure function of the arguments and the environment and so cannot have made a connection: `decomposition`, `slow-backend` and `revision-sweep` (as `--only` values), `--profile`, `--poll-ms`, `--heartbeat-ms`, `--backend-latency-ms`, `--node-binary`, and `--backend memory` and `--backend both`, each with its own sentence naming why. A refusal comes before a missing input is noticed. The flags of the remote rig are unknown to a local run.
4. Secrets never appear on a command line, where `ps` shows them: the rig takes the name of an environment variable (`--client-secret-env`, `--admin-secret-env`, `--control-token-env`, `--backend-url-env`) and a variable that is not set is refused by name. `Secret` has no `Debug` that shows its value.
5. Nodes are given as `--node <data-url>,<control-url>,<ops-url>` for each, or as one Cloud Map name with `--nodes-name` and the three ports. A name is resolved with the system resolver; a node of the name is made for each distinct address, in address order, and a host that does not resolve, or a name that resolves to no address, is refused at the command line. The resolver is injected, so the cases are tested without a network.
6. The control token is taken from `/oauth2/token` as `--admin-id` with its secret (decision 31), or given ready as `--control-token-env`, which is how a test against the local cluster, whose control port trusts the cluster's own issuer, gives it.

## Consequences

A benchmark body that reads a node's `/proc` cannot be made generic by accident: it asks `process()` and the compiler shows where it assumed one. The local rig's output is the same as before the move (the method is in the commit that did it). The remote rig needs a body of its own for `connections` and takes its figures of the node's CPU from the Backend and `/metrics` only.

## Alternatives considered

- A second binary for the remote rig: rejected by decision 2; it would copy the bodies.
- A `dyn Rig`: the bodies are generic functions, never stored, and an `async fn` in a trait is not dyn-compatible.
- Credentials as flag values: they would show in the process list of the bench host.

## Amendment

Decision 2 holds as: the remote rig starts no node, no Redis and no container and reads no `/proc`. It does start Responder processes on the bench host and runs the reset command; the seam test names what the remote modules must not mention and which module alone may start a command, and the private constructor of `NodeProcess` holds the rest ([ADR 1207](1207-the-remote-rig-is-proven-against-a-local-cluster-by-tests-of-ostrel-e2e-that-build-the-harness-and-its-seam-is-proven-by-what-the-module-can-name.md)). `stream-window` is refused on the remote rig ([ADR 1210](1210-a-figure-of-the-remote-rig-is-attached-to-the-section-that-gave-it-divided-only-among-the-nodes-that-served-it-and-a-reading-that-cannot-be-taken-fails.md)).
