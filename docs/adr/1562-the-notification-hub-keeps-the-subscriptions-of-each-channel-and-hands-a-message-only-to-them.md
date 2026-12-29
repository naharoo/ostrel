# 1562. The notification hub keeps the subscriptions of each channel and hands a message only to them

- Status: Accepted. Supersedes [0813](0813-a-waiting-party-keeps-a-call-watch-of-its-own-and-the-hub-keeps-walking-every-open-subscription-for-each-message.md) where it keeps the hub walking every open subscription
- Date: 2026-12-29

## Context

[0813](0813-a-waiting-party-keeps-a-call-watch-of-its-own-and-the-hub-keeps-walking-every-open-subscription-for-each-message.md) kept a call watch for each waiting party and left `Hub::publish` taking the mutex of the hub, collecting every open subscription and asking each whether it holds the channel. The cost of a message was proportional to the subscriptions open.

The research round (`benchmarks/deferrals-research.md`, "Held calls") measured the node's CPU per call of 4 000 calls at 64 in flight while K calls were held open: 1 052-1 107 us with 1 held, 2 100-2 157 us with 1 000, 4 632-4 895 us with 8 000 and 38 175-39 120 us with 20 000. The profile put 5.2 % of the node on the hub walk at 64 subscriptions.

## Verdict of the record

The hub walk was **not** the cause of the superlinear cost of held calls, and the win measured was at most 6 %, inside the ranges of the runs. The index is kept as the plainer structure, not as the fix of that cost.

## Decision

- The hub keeps its open subscriptions by channel, in addition to the list of all of them. `publish` takes the subscriptions of the channel of the message and hands it to those.
- A subscription is forgotten by the hub when its stream is dropped, not at the next open, so that the index holds no channel that nothing holds.
- The behaviour is unchanged: every subscription that holds a channel receives its messages, in the order the hub received them.

## Consequences

The work of a publish no longer grows with the subscriptions that do not hold its channel; the Redis adapter's test counts the subscriptions a publish examines with 1 000 open (1 examined, 1 000 before).

Measured on the rig, five alternating rounds a side of the same load, the node's CPU per call at 64 in flight with K held, median [min-max]:

| held K | before | after |
|---|---|---|
| 1 | 972 [935-975] us | 917 [912-937] us |
| 1 000 | 1 835 [1 812-1 950] us | 1 800 [1 762-1 840] us |
| 8 000 | 4 027 [3 865-4 360] us | 3 807 [3 600-4 045] us |
| 20 000 | 36 240 [31 967-39 630] us | 34 252 [32 357-41 270] us |

The index gains at most 6 %, inside the ranges at 1 000 and 20 000. The walk is therefore not the main cost of a held call, and the growth of the cost with the calls held, which is still 2 times at 1 000 and 37 times at 20 000, has another cause that the record names as open.

## Alternatives considered

- Leaving the walk and recording the number: the walk is a cost proportional to a count the node does not bound, and the index is the plainer structure.
