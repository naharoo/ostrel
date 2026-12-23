# 1221. The poll of a party whose call's notifications are delivered doubles up to thirty seconds

- Status: Accepted
- Date: 2026-12-23

## Context

The first measurement on the deployed environment put the ceiling of held calls at about 6 000 on a `cache.t4g.medium` and 11 000 on a `cache.m7g.large`, against a target of 20 000 per node. Every idle held call read its status from the Backend every `poll_interval` (1 s), and each read runs one script of about fourteen hash reads on a single-threaded engine: N held calls cost about N scripts a second, whatever happened to them.

The poll is the safety net for a lost notification. Notifications are lost per channel, when a pub/sub connection drops or goes silent, or when a subscription's inbox overflows, and not per call, so the net costs every call a read a second to cover a failure that, when it happens, happens to many calls at once and can be told.

Until now the Backend could not tell. A reopened Redis pub/sub connection resubscribed its channels and left every open subscription as it was: nothing told a party that notifications published meanwhile were gone.

## Decision

The maintainer's decision of 2026-12-23.

- **The poll of an idle party doubles while its notifications are delivered.** A party whose call watch is delivering (it holds a subscription, and the Backend has not said its delivery is interrupted) is told, with each read of its call that found nothing, how many such reads came before. The next wait is the poll interval doubled that many times, up to `IDLE_POLL_CAP` (30 s), never beyond the call's deadline nor the party's own, and never below the poll interval. A poll interval beyond the cap is not shortened.
- **Anything that may carry news starts the count again** and reads the call at once: a notification of the call, a `Delivery` notice of either kind, the opening of the party's watch, a cancel of the party, and a read that sent the party anything (a branch or a progress report): such a read found news, which a lost wake would have left to the poll, and is no idle read. The keepalive reads the call as before; it carries no news of the channel, so it does not start the count again.
- **A party whose watch does not deliver polls every poll interval, exactly as before:** no subscription (the Backend publishes none, refused it, did not make it in time, or ended it), or a delivery the Backend said is interrupted.
- **The Backend says so.** `Event::Delivery(Delivery)` is an event no channel carries and nothing publishes: an adapter whose delivery can lapse puts it in the subscriptions it lapsed for. `Interrupted` means notifications published from now on may not arrive; `Resumed` means delivery is back, or the subscription's inbox dropped events, so what was published since the last notice may be missing. The Redis adapter tells every subscription holding a channel of a pub/sub connection `Interrupted` when the connection drops or stops answering and `Resumed` once it is subscribed again; a subscription made while its connection is down starts `Interrupted`; an inbox that dropped its oldest events ends what it kept with `Resumed`. The memory adapter never lapses and tells no notice of that kind; its inboxes drop their oldest event as the Redis adapter's do and end what they kept with `Resumed` as well (F472).
- The listeners that wait on a call without a held stream (the long poll of the HTTP edge, the status read) are not changed. The poll of a stream's channels and the polls of queues, registrations and contracts are not changed.

## Consequences

The idle cost of a held call falls from one script a second to one every 30 s once it has been idle for about a minute (reads at 0, 1, 3, 7, 15, 31 s and every 30 s after), about thirty times, which makes the 20 000 connections of a node a target that can be tried.

The trade, stated plainly: a change whose notification is lost while the channel is also reported healthy is now answered within 30 s and not within 1 s. That needs both failures at once. The cases the adapter can see (a connection that dropped, a peer that stopped answering a `PING` within the command timeout, an overflowed inbox) are told and answered at once and then at the poll interval. Delivery of what the Backend does announce is not weakened: every read an event or a notice asks for is still made at once, and the deadline of the call and of the party are still read when they come.

What is left, as far as the code and Redis show:

- **A pub/sub connection that answers `PING` and is attached to a server that no longer receives the cluster's publishes**, behind Sentinel: a primary that was failed over and that Sentinel has not reached yet (cut off from the new primary, reachable from this node). The adapter resolves the primary through the Sentinels for every connection it opens, command or pub/sub, and a failover moves a pub/sub connection only by dropping it: Sentinel sends `CLIENT KILL TYPE pubsub` (and `normal`) to an instance it reconfigures as a replica, which the adapter sees as a drop, tells `Interrupted`, reopens on the primary Sentinel names then and tells `Resumed`. A demoted primary that stays reachable is a replica of the new one and replicates `PUBLISH` to its subscribers, so it does not go deaf either. The window is the time Sentinel takes to reach the old primary, in which the calls of this node wait up to 30 s for a lost wake; the node's command connections stay on that primary meanwhile too, so its own writes are as stranded as its notifications, which is a failure of the deployment that no poll interval repairs. It is accepted, and the adapter does not compare the address a connection went to with the one Sentinel names now.
- **The adapters of other parties** that never tell `Delivery` are trusted as before.

A party that reads after an interruption starts counting from none again, so a flapping connection costs the poll interval, which is what it cost before.

A third-party Backend adapter that never tells `Delivery` is trusted to deliver whenever it holds a subscription; one that does not should tell, or its parties wait up to 30 s for what its notifications lose.

The keepalive (30 s on a stream, 15 s on server-sent events) reads the call as it did, so the longest idle wait is the smaller of the cap and the keepalive.

## Alternatives considered

- **A fixed longer poll for every call.** Rejected: it weakens the answer to a lost notification for the parties whose channel is known to be broken, which is the case the net exists for.
- **Backing off only for calls older than a minute, the 5 s the spec allowed.** Rejected: five seconds is a five-fold saving, not thirty, and it does not move the ceiling to the target.
- **One shared reader per channel instead of one read per call.** Rejected for this change: a larger design that changes how a call is read, not how often.
