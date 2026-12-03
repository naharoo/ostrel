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
