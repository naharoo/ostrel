# 0538. The loss of an accepted call under a rolling restart was the SDK's: a re-attach spent the call's whole deadline on one connection attempt, and the preStop wait only hides it

- Status: Accepted. Amends [0536](0536-the-node-pod-waits-before-it-stops-because-a-node-with-nothing-to-drain-stops-before-the-service-withdraws-it.md)
- Date: 2026-12-15

## Context

[ADR 0536](0536-the-node-pod-waits-before-it-stops-because-a-node-with-nothing-to-drain-stops-before-the-service-withdraws-it.md) put a `preStop` wait in the example manifests because `kind` clause 6 lost an accepted call in about three runs of fourteen, and left the cause unproven. It is proven now. With the `preStop` hook taken out of a copy of the manifests and the nodes and the caller at debug level, 13 runs lost a call twice with the same timeline (the logs are kept under `.brief/7a-run6` and `7a-run13`, by call id):

1. A node accepted the call and, within a millisecond, ended the caller's stream with the draining frames (`Moved`, `DRAINING`): it had nothing else to drain and stopped.
2. The SDK re-attached 60 ms later. The first attempt failed at once (`tcp connect error`: the connector's IPv6 try was refused) and was tried again.
3. The second attempt connected to the NodePort's IPv4 address and nothing ever answered the SYN (the logs show the connector start on `10.178.5.2:30700` and never finish; that the proxy sent it to the pod that was gone is inferred, no packet was captured). `re_attach` of `handle.rs` bounded one attempt by the call's whole remaining deadline (29.9 s), so the attempt ended at the deadline, 30 s after the break, with `DeadlinePassed` (`DEADLINE_EXCEEDED`, executed unknown), and no node ever saw an attach.

The Responder's log says it finished the call (`finished stream-1378`; that log has no times, so that it finished before the caller gave up is not shown). The Backend's record was not read (the cluster is gone when the caller ends): that the result existed in the Backend is inferred and not seen.

`master` has the defect: nothing in these paths changed since it was written.

One more run lost an accepted call differently (`OVERLOADED`, executed `NO`): it was accepted by a node while the Responder's own node drained, and no Responder ever received it. That is a different cause and is not closed here (a row of `DEFERRED.md`).

## Decision

The SDK's part is fixed in the SDK ([ADR 0539](0539-every-channel-has-a-connect-timeout-and-one-attempt-to-re-attach-or-to-open-a-session-has-a-bound-of-its-own.md), [ADR 0540](0540-an-attempt-nobody-answered-gives-the-connection-up-and-the-next-one-connects-anew.md)). The node is not changed: a node that stops accepting before the Service has withdrawn it is what a rolling restart does, and a caller that survives it does not depend on how long a node lingers. The `preStop` wait stays in the example as the usual Kubernetes practice and is described as what it is: it spares callers a reconnect to a node that is about to stop, it is not what keeps their calls. A deployment without it loses no accepted call to this cause.

## Result

Without the `preStop` wait and with the SDK as fixed, 12 `kind` runs ended: 11 lost nothing (in one the log shows the fix at work: the connection attempt timed out after 10 s, the re-attach was given up and made again, and the call was answered), and 1 lost an accepted call as `OVERLOADED` (the cause not found and not the one fixed here; none ended `DEADLINE_EXCEEDED`). With the hook as committed, two runs lost nothing. That is not the ten clean runs the round asked for; the unexplained loss is why.

## Consequences

ADR 0536's description of the wait as the guard of a call's deadline no longer holds; its decision (the wait and the grace period) stands. The manifest comment and the deployment guide say what the wait is for.
