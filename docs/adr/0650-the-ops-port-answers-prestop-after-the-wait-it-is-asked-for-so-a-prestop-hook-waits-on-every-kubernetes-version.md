# 0650. The ops port answers /prestop after the wait it is asked for, so a preStop hook waits on every Kubernetes version

- Status: Accepted. Amends [0536](0536-the-node-pod-waits-before-it-stops-because-a-node-with-nothing-to-drain-stops-before-the-service-withdraws-it.md), [0557](0557-the-example-manifests-leave-the-replica-count-to-the-autoscaler-name-kubernetes-1-30-for-the-native-prestop-sleep-and-say-how-the-migrate-job-is-rolled.md)
- Date: 2026-12-18

## Context

The example Deployment waited 5 s in `preStop` with the native `sleep` action, which needs Kubernetes 1.30; the image
has no shell, so on an older cluster no hook could wait. The milestone's plan built the alternative by default and
kept "state 1.30 instead" as the recommendation, which ADR 0557 had taken.

## Decision

- `GET /prestop?seconds=N` on the ops port `[SD]` answers `200 ok` once N seconds of the node's clock have passed.
  N is a whole number from 0 to 60; anything else is a 400 naming the bound. It reads nothing and answers the same
  whether or not the node is ready, since a stopping node is the one that is asked.
- The example's hook is `httpGet: { path: /prestop?seconds=5, port: ops }`. The kubelet waits for the hook before it
  signals the container, so the pod keeps serving for the wait on every version.
- The route is on the unauthenticated, cluster-internal ops port like the probes. A request holds a connection for up
  to 60 s; the port's connections are cut at the end of the shutdown as before.
- `node.ready_grace` (ADR 0640) is the in-process form of the same wait; the two add up.

## Consequences

- `kind-acceptance` runs on a node image below 1.30 as well as the current one.
- A deployment that does not copy the example loses nothing.
