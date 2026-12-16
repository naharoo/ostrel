# 0535. The example manifests differ from the sketch of the appendix in what the node as built reads and serves

- Status: Accepted. Amended by [0557](0557-the-example-manifests-leave-the-replica-count-to-the-autoscaler-name-kubernetes-1-30-for-the-native-prestop-sleep-and-say-how-the-migrate-job-is-rolled.md)
- Date: 2026-12-15

## Context

The appendix of Kubernetes examples sketches a Deployment whose environment holds `OSTREL_SIGNING_KEYS`, `OSTREL_REDIS_URL`, `OSTREL_COOKIE_KEY` and `OSTREL_UI_CLIENT_SECRET`, and a migrate Job. The node as built reads the first two; `control.session` and `auth.control.ui` are accepted and do nothing yet (`config check` warns of them), so a config that names the cookie key or the UI secret is not a config that checks with no warning. The control port accepts only tokens of a configured issuer, and the example needs one that exists in a bare cluster.

## Decision

`deploy/examples/` holds one file per object kind of the deployment chapter (namespace, Redis for the example, ConfigMap, migrate Job, node Deployment, Services, PodDisruptionBudget and HorizontalPodAutoscaler), applied in file-name order, with one Secret template, `secret.yaml.example`, whose extension keeps `kubectl apply -f deploy/examples/` from applying placeholders. The disagreements with the appendix, each the node as built winning:

- The Secret holds `OSTREL_SIGNING_KEYS` and `OSTREL_REDIS_URL` only; the cookie key and the UI client secret come with the UI.
- The config trusts the tokens the cluster issues itself on its control port (issuer `auth.client.issuer`, keys served at `/.well-known/jwks.json` of the internal listener) and gives the admin role to the client `example-admin`, so no external identity provider is needed to push a contract. A real cluster replaces the issuer and the role.
- Both example clients share the documented secret `example-secret`; the config holds only its hash.
- The Redis of the example is one pod with no persistence and no password, annotated `ostrel.io/example-only`.
- Probes are on the ops port, and the Service named `ostrel-internal` in namespace `ostrel` is the appendix's `ostrel-internal.ostrel.svc:7700`.

A test of the `ostrel` crate parses every file, runs the ConfigMap's config through the real check, and holds each port, probe path, the user, the image tag and the grace period against the node's own values.

## Consequences

The examples start as they are. Anyone who copies them must replace the issuer, the clients' hashes and the Redis. The client-as-operator trust is an example convenience that the operations guide says plainly is not a production design.
