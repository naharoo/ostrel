# 0781. A party may be refused once for a slot of the pool a failover left dead, and zero refusals is not promised

- Status: Accepted. Amends [0623](0623-a-read-a-party-waits-on-is-made-once-more-when-it-failed.md)
- Date: 2026-12-18

## Context

A node repeats a read a party waits on once when it failed ([ADR 0623](0623-a-read-a-party-waits-on-is-made-once-more-when-it-failed.md)). The pool of the node's command connections to Redis has a slot per connection, every command takes the next slot, and a connection that failed is replaced by itself. After a failover that closed the connections to the old primary, each slot of a pool of N is dead until a command meets it, so the repeat of a read that met one dead slot goes to the next slot, which is dead too unless something replaced it meanwhile. A pool of several slots therefore cannot promise that the party is told nothing: a read can be refused up to once for every two slots, and never again once the slots are replaced. The row of `DEFERRED.md` asked for the zero.

## Decision

Zero refusals is not promised for a pool of more than one slot, and no mechanism is added to promise it. The promise of the node is the one `failover_reads` pins: a read of the call is refused at most once for every two slots of the pool and never after the pool has been used once, and with one slot the repeat meets a replaced connection, so the read is answered (`m8_failover`: a node with a pool of one slot, no loop of which uses the Backend while it sleeps on a clock nobody moves, answers the first read after the failover, and fails without the repeat).

Replacing every slot of the pool at once when a connection fails would give the zero, and is not done: it trades a bounded, transient `INTERNAL` that the party reads again for a burst of connections to a Backend that is already recovering, and it changes the pool's rule that a connection is replaced by the command that meets it.

## Consequences

A caller attached at a failover can still be told `INTERNAL` once per dead slot, as before, and reads again; the retry the SDK makes of an attach and the Responder's backoff are what cover the rest. The row of `DEFERRED.md` that listed the two unproven halves is deleted: the repeat is shown end to end, and the zero is refused by this decision.

## Alternatives considered

- Replace the whole pool when one connection of it fails: it removes the refusal and doubles the load on a recovering Backend, and it makes a pool slot's failure everyone's.
- Repeat a read once per slot of the pool: it needs the node to know how many slots are dead, which the pool does not report, and it makes a read's latency grow with the pool.
