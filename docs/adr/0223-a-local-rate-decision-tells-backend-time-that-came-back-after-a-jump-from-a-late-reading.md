# 0223. A local rate decision tells Backend time that came back after a jump from a late reading

- Status: Accepted
- Date: 2026-12-10

## Context

A node enforcing a `local` quota decides each call at the Backend time it read, taken as no earlier than the latest arrival its ledger has seen: arrivals are in time order whatever order the node's tasks reach the ledger in, and the time never goes back inside the ledger. A reading that jumped ahead (Backend time stepped forward, or an offset the node read once) became the latest and held: when the readings returned to the true time, every call was still decided at the jumped instant, so a rate whose arrival time had been pushed there refilled nothing until real time reached it. The spec's bound for `local` quotas (the cluster is held to at most its share) never failed; the node under-admitted, for as long as the jump was long.

## Decision

- **A late reading and a return are told apart by how far behind the latest arrival the reading is.** A reading behind it by at most `LATE_READING` (10 s: far longer than a task is held between reading the clock and reserving, far shorter than any jump worth correcting) is a late reading, and is decided as arriving with the latest, as before.
- **A reading further behind is Backend time coming back.** The ledger shifts every rate key back by the span the reading lagged (every unsettled arrival and the floor of every settled run) and decides the call at the reading. What each rate had left when the jump was followed is what it has left after the shift, and the time that never passed refills none of them; the node's own readings refill it from there.
- **What is guaranteed.** The shift never gives a rate more left than it had: a node admits no more than its share because Backend time came back. The jump itself is not undone: the reading that jumped ahead refilled the rates it was decided at, as any reading ahead does, and that cannot be told from honest time on the way forward.
- **What is accepted.** A task held longer than `LATE_READING` between its reading and its reserve is taken for a return: the rates are shifted back by that lag, so the node admits less for at most that span of its own time, and never more. Concurrency slots do not depend on time and are untouched.

## Consequences

- After a return a rate refills from the readings the node takes then, so it waits no longer than it would have without the jump. The row in `DEFERRED.md` is deleted.
- Tests on injected readings pin the return, the boundary (exactly `LATE_READING` is late, one microsecond more is a return) and that the burst the state held is not exceeded.
