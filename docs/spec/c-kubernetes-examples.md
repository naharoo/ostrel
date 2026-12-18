# Appendix C — Kubernetes examples (illustrative)

Responder pod projected token (client federation):

```yaml
volumes:
  - name: ostrel-token
    projected:
      sources:
        - serviceAccountToken:
            path: token
            audience: ostrel
            expirationSeconds: 3600
containers:
  - name: worker
    env:
      - { name: OSTREL_ENDPOINT, value: "http://ostrel-internal.ostrel.svc:7700" }
    volumeMounts:
      - { name: ostrel-token, mountPath: /var/run/secrets/ostrel, readOnly: true }
```

Ostrel Deployment essentials: `args: ["serve", "--config", "/etc/ostrel/ostrel.yaml"]`; readiness `/readyz` and liveness `/livez` on 9090; `terminationGracePeriodSeconds: 40`; env from Secret for `OSTREL_SIGNING_KEYS`, `OSTREL_REDIS_URL`, `OSTREL_COOKIE_KEY`, `OSTREL_UI_CLIENT_SECRET`; migrate Job `args: ["migrate", "--config", …]` run before rollout.

The manifests under `deploy/examples/` differ from this sketch in these ways `[SD]` ([ADR 0535](../adr/0535-the-example-manifests-differ-from-the-sketch-of-the-appendix-in-what-the-node-as-built-reads-and-serves.md), [ADR 0536](../adr/0536-the-node-pod-waits-before-it-stops-because-a-node-with-nothing-to-drain-stops-before-the-service-withdraws-it.md), [ADR 0650](../adr/0650-the-ops-port-answers-prestop-after-the-wait-it-is-asked-for-so-a-prestop-hook-waits-on-every-kubernetes-version.md)): the grace period is 45 s, which covers a 5 s `preStop` wait (an `httpGet` of the ops port's `/prestop?seconds=5`), the 30 s drain and the 5 s shutdown grace, with room; the config trusts the tokens the cluster issues itself on its control port, and the client `example-admin` holds the admin role (`auth.client.control.roles`), which no cluster should keep; both example clients share the secret `example-secret`, whose hash is published in the ConfigMap, and the examples say in their own text that they are not for production; and Redis is one pod with no persistence and no password, annotated `ostrel.io/example-only`. The cookie key and the UI client secret of the sketch are in the Secret template, as the UI is on by default.
