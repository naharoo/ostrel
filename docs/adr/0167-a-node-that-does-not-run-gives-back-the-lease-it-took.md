# 0167. A node that does not run gives back the lease it took

- Status: Accepted
- Date: 2026-12-07

## Context

The start writes the node's lease before it binds its ports, and only the drain gave it up. A start that aborted at a bind, or at any later step, left the lease in the Backend for `LEASE_TTL`, so every node counted one node too many (`Backend::nodes`): a local quota's share is cut by it, and anything else that reads the node list sees a ghost. The end-to-end quota scenario met it when the harness started a node again after its ports were taken by another process.

## Decision

- One place owns what a starting node took and must give back (`Taken`): the lease, noted before it is renewed so that a renewal that failed after it was written is given up too. The end of every start passes through it: a start that was stopped or that aborted gives the lease up and a start that ran leaves it to the drain, which hands it over when the node becomes ready.
- Giving the lease up is best effort. A Backend that refuses is logged as a warning, and the abort the start reports is the one that happened; the exit code of an abort stays 1, and a stop during the start exits 0.

## Consequences

No node is left in the cluster by a start that did not run, which `startup_abort` shows end to end on a held port. A Backend that is unreachable keeps the lease until it expires, as it does for a node that is killed.
