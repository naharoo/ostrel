# 0537. Clause 6 runs the examples on a kind cluster with a Responder and a caller outside it, and a call that broke before it was accepted is repeated and counted

- Status: Accepted
- Date: 2026-12-15

## Context

Clause 6 asks the released image to pass the first acceptance criterion of M1 on a cluster started from `deploy/examples/`, and decision 4 asks the pull request to prove it with `kind` and an in-cluster Redis. The checkout has no cluster tooling in its build container and the host may be a Mac, so a binary built for the cluster's architecture cannot run on the host.

## Decision

`scripts/kind-acceptance.sh` creates a `kind` cluster of a pinned release and node image (its own name and kubeconfig, the current context never read), loads the image `ostrel:<version>` of `just image` under the tag the manifests name, applies the files of the examples in order, waiting on the conditions of each (Redis ready, the migrate Job complete, the node rollout), and removes the cluster, its containers and its directory on every exit. The Responder and the caller are the static binaries of `just kind-helpers` (`ostrel-e2e-responder`, `ostrel-e2e-kind-caller`), run as containers of the release image on the Docker network of the cluster's node, reaching two NodePorts of a Service the script adds. The caller pushes the contracts, waits until the cluster lists three nodes alive, calls through twelve clients, then runs unary calls without end while the script restarts every node with `kubectl rollout restart`, and fails on the first call that was accepted and is not answered. A call whose stream broke before it was accepted is repeated by the caller and counted, because the op takes no idempotency key and the SDK does not resubmit it; the count is printed. The script does not assert how the connections spread over the nodes: a Service spreads them at random.

## Consequences

The run takes about two minutes after the image and the helpers exist. CI runs it as the job `kind-acceptance`. The rollout is governed by the Deployment's `maxUnavailable: 0` and `maxSurge: 1`; the PodDisruptionBudget governs evictions, which a rollout does not make, so the script prints the budget and does not claim it did the work.
