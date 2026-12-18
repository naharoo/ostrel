# 0536. The node pod waits before it stops, because a node with nothing to drain stops before the Service withdraws it

- Status: Accepted. Amended by [0538](0538-the-loss-of-an-accepted-call-under-a-rolling-restart-was-the-sdks-a-re-attach-spent-the-calls-whole-deadline-on-one-connection-attempt-and-the-prestop-wait-only-hides-it.md), [0557](0557-the-example-manifests-leave-the-replica-count-to-the-autoscaler-name-kubernetes-1-30-for-the-native-prestop-sleep-and-say-how-the-migrate-job-is-rolled.md); amended by [0650](0650-the-ops-port-answers-prestop-after-the-wait-it-is-asked-for-so-a-prestop-hook-waits-on-every-kubernetes-version.md)
- Date: 2026-12-15

## Context

A node that receives `SIGTERM` marks itself not ready, stops accepting connections, sends the draining frames and exits as soon as no connection is left. A node with nothing in flight does this in a few milliseconds. The Service takes a pod out of its endpoints some time after the pod stops being ready, and the proxy on the node keeps sending new connections to the pod meanwhile. A connection sent to a pod that is already gone is not refused: its SYN is not answered, and a client with no connect timeout waits for it.

Seen on the `kind` acceptance of clause 6: with the Deployment as the appendix sketches it (`terminationGracePeriodSeconds: 40`, no `preStop`), a stream of unary calls kept running while every node was restarted lost an accepted call in about three runs of fourteen. The call's stream ended with the draining frames in the same millisecond as its acceptance, the SDK re-attached, no node ever saw the attach, and the call ended `DEADLINE_EXCEEDED` with the interruption `the call's deadline passed while the sdk was re-attaching to it`. Another run lost a call that broke before it was accepted and ended `UNAVAILABLE` (the SDK does not resubmit an unkeyed call, as the specification says). With a `preStop` sleep of 5 seconds eight runs in a row lost nothing. Eight clean runs are evidence, not proof, of the cause.

## Decision

The example's node container has `lifecycle.preStop.sleep.seconds: 5` (the native sleep action: the image has no shell), and `terminationGracePeriodSeconds` is 45: the wait, `node.drain_timeout` and `node.shutdown_grace` of the example's config, and 5 seconds of room. The specification's rule (at least `node.drain_timeout` plus 5 seconds, and the shutdown grace beyond its default) still holds; the appendix's 40 does not cover the wait and is replaced. The test of the examples computes the sum from the config and the manifest.

## Consequences

Every rollout takes 5 seconds longer per node. A cluster older than the version of Kubernetes that has the native sleep action needs another way to wait. The SDK's re-attach has no timeout of its own on a connection attempt that is never answered: the call's whole remaining deadline is spent on it. That is a defect the wait hides and does not remove; it is a row of `DEFERRED.md`.

## Alternatives considered

Making the node wait itself before it stops accepting connections. It would hold for every deployment, but it changes the drain's observable timing and the specification's steps, which are the maintainer's.
