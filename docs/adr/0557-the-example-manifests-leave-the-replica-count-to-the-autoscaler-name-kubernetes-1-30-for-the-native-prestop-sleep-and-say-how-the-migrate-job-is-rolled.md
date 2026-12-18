# 0557. The example manifests leave the replica count to the autoscaler, name Kubernetes 1.30 for the native preStop sleep and say how the migrate Job is rolled

- Status: Accepted. Amends [0535](0535-the-example-manifests-differ-from-the-sketch-of-the-appendix-in-what-the-node-as-built-reads-and-serves.md), [0536](0536-the-node-pod-waits-before-it-stops-because-a-node-with-nothing-to-drain-stops-before-the-service-withdraws-it.md). Amended by [0650](0650-the-ops-port-answers-prestop-after-the-wait-it-is-asked-for-so-a-prestop-hook-waits-on-every-kubernetes-version.md)
- Date: 2026-12-16

## Context

`40-node.yaml` set `replicas: 3` and `60-disruption-and-scaling.yaml` had an autoscaler on the same Deployment, so each
`kubectl apply` of the directory reset the autoscaler's count to 3. The native `preStop` `sleep` action is beta and on by default
from Kubernetes 1.30, and nothing said so. The migrate Job's template cannot change, so on an upgrade the apply of the directory
is refused for the Job while the nodes' apply goes on, and the order lives only in a comment.

## Decision

The Deployment names no `replicas`; the autoscaler's `minReplicas: 3` owns the count (the kind acceptance, whose cluster has no
metrics API, scales the Deployment to 3 itself). The manifest and the guide name Kubernetes 1.30 as the minimum for the native
`sleep`. The guide gives the upgrade order with its delete step (delete the finished Job, apply it, wait for it to complete,
apply the nodes).

## Consequences

A cluster with no metrics API never raises the Deployment above one node; the guide says so. The Deployment is created with one
replica until the autoscaler first reads its metrics.
