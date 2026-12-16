# 0558. A heartbeat step asks the renewal of the leases and the pass of the attempts at once, each kept or given up on its own, and config check warns of a heartbeat interval not above the Redis command timeout

- Status: Accepted. Amends [0518](0518-a-heartbeat-step-the-backend-has-not-answered-when-the-next-heartbeat-is-due-is-given-up-and-the-stalled-renewals-of-the-completeness-scenario-were-responders-the-harness-had-killed.md)
- Date: 2026-12-16

## Context

A heartbeat step of a Session asked the Backend to renew the leases of its registrations and then, after that answered, to take the pass of its attempts, which renews the attempt leases and re-arms their progress expiry. One deadline of one heartbeat interval bounded both together. A Backend that is slow but working, or a Redis pool slot that is being replaced after a command timeout, can make the first call take most of the interval: the deadline then cut the step while the second call was waiting for its turn or in flight, the attempt leases of the pass were not renewed, and the next heartbeat did the same. After the attempt lease ttl the running attempts of a live Responder ended `RESPONDER_LOST` or by progress expiry. The last review of the fix rounds found it.

## Decision

The two calls are two use cases of the Session, `ask_to_renew` and `ask_progress`, and the step asks both at once, each given the whole of the one deadline wait the step has. What the Backend answered by the deadline is kept, and what it did not is a lost answer, as before: a lost renewal tells no lease gone, and a lost pass keeps the reports of the pass to be sent again with their ids at the next one. So a step cut part-way books the answered part (a lease the Backend said was gone is released) and keeps the other to go again. The deadline stays one wait for each step, announced as one instance per Session, and an answer in hand when the deadline comes is still the answer of the step.

What the sequential form guaranteed, and whether anything relied on it: it asked the renewal before the pass of the same step. The two are independent Backend operations, each atomic, on different keys (a registration's lease, an attempt's lease), and neither reads the other's result; the Responder is acknowledged only once both are booked, which is unchanged. Nothing in the node, the Backend adapters or their tests relied on the order; the Backend may now see the two calls in either order, or together on two pool connections, and the memory and Redis adapters each apply them atomically.

`ostrel config check` warns of a `responders.heartbeat_interval` that is not greater than `backend.redis.command_timeout`, with the stable code `HEARTBEAT_NOT_ABOVE_COMMAND_TIMEOUT`, for a Redis Backend only: a command that times out then outlasts the interval and its step is given up at the deadline. It is a warning, not an error, because the cluster still holds its leases (the step is given up on each part separately). It prints after the warnings of the quotas and before those of the inert sections, as the others do, and is documented with them in the configuration chapter.

## Consequences

A slow renewal can no longer starve the attempts' progress, nor the other way round. The Backend sees two calls where it saw one after the other; a heartbeat costs the larger of the two latencies, not their sum. A test holds one call, answers the other and ends the deadline, in each direction, and cuts a step part-way through.
