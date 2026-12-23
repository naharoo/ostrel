# Skill evals

Realistic user prompts for each skill in this directory. They are rerun on every revision of a skill (and on every change to the configuration, CLI, deployment artefacts, contract options, registry rules, SDK APIs or edges the skill describes): give each prompt to a coding agent with only the skill installed, and check that it triggers the expected skill, reads the named reference files, and answers correctly from them without the Ostrel repository. The results of the run are recorded in the pull request that revises the skill.

How to read an entry: the **prompt**, the **skill** expected to trigger, the **references** that answer it, and what a correct answer must contain.

## ostrel-ops

### 1. Deploy on EKS with ElastiCache behind Sentinel

> We want to deploy Ostrel on EKS with ElastiCache behind Sentinel. Pick what's right and write the manifests.

- Skill: `ostrel-ops`.
- References: `SKILL.md` (decision path, Kubernetes shape, hardening deltas), `references/deployment.md` (Backend requirements and managed Redis; the eight manifests).
- Must contain: the agent states the two supported shapes (standalone with a failover address that follows the primary, or a Sentinel-managed set) and tells the user to verify which one their ElastiCache setup offers, rather than inventing Sentinel endpoints, or asks; Redis Cluster mode is not supported; `maxmemory-policy noeviction` set in the parameter group; ACL with `&PREFIX*`; TLS; migrate Job before the Deployment; no `replicas` with an HPA; 45 s grace with the `/prestop` hook; federation with the EKS OIDC issuer; secrets by `*_env`; no mutation without asking.

### 2. Config for two listeners with TLS and a Redis Sentinel Backend

> Write the ostrel.yaml for two listeners with TLS and a Redis Sentinel Backend.

- Skill: `ostrel-ops`.
- References: `references/configuration.md` (backend, listeners, the full example), `SKILL.md` (configuration workflow).
- Must contain: `backend.kind: redis`, `mode: sentinel`, `sentinel.master_name` and `nodes`, the Redis URL by `url_env`; two data listeners each with `tls: {cert_file, key_file}` (not on the control or ops port); `expose` labels; `ostrel config check --config` as the verification step; secrets only as references.

### 3. Node pods restart and in-flight calls fail

> Our Ostrel node pods keep restarting and in-flight calls fail. Diagnose.

- Skill: `ostrel-ops`.
- References: `references/operations.md` (troubleshooting by outcome, rolling restarts), `references/deployment.md` (probes, termination grace and drain).
- Must contain: read-only first steps (`kubectl describe`/`logs`, `ostrel ctl calls get`, `/readyz` body); distinguishes streaming calls ending `STREAM_INTERRUPTED` by design from unary calls; `UNAVAILABLE`/`executed: UNKNOWN` without an idempotency key; termination grace against the drain sum; migrate-before-rollout; OOM and `/livez`; `OVERLOADED` and `wait_for_responder` for Responder moves; does not restart or delete anything without asking.

### 4. Rotate the signing keys without downtime

> Rotate Ostrel's signing keys without downtime.

- Skill: `ostrel-ops`.
- References: `references/operations.md` (rotating a signing key), `references/configuration.md` (`auth.client.signing_keys_*`).
- Must contain: three rolling restarts in order (add `verify_only`; promote to `active` and demote the old; remove after `token_ttl` plus skew); `ostrel keygen --kind signing` run by the user, key never printed into the chat or a file; NTP note; confirmation before any apply.

### 5. Upgrade to a new version

> Upgrade our Ostrel cluster to the next release.

- Skill: `ostrel-ops`.
- References: `references/operations.md` (upgrading), `SKILL.md` (version awareness, safety rule).
- Must contain: checks the deployed version with `ostrel version` and prefers the deployed version's docs on mismatch; `ostrel config check` with the new binary first (the UI keys); one migrate Job to completion before rolling nodes; the delete/apply/wait/apply sequence rather than re-applying the directory; confirmation before each mutation.

### 6. Operator access with SSO and roles

> Set up SSO so our platform team can use the Ostrel UI and `ostrel ctl`, with a read-only role for developers.

- Skill: `ostrel-ops`.
- References: `references/configuration.md` (control, auth.control), `references/operations.md` (ostrel ctl, the UI and MCP).
- Must contain: `control.public_url` (https), `control.session.cookie_key_env`, `auth.control.issuers`, `roles` as CEL over `control`, `ui` and `cli` blocks, `ostrel ctl login`, `OSTREL_TOKEN` for CI; the control port is plaintext and internal.

### 7. A deployment on ECS or VMs

> Can we run Ostrel on ECS instead of Kubernetes? How do the migrations and shutdown work?

- Skill: `ostrel-ops`.
- References: `SKILL.md` (other platforms), `references/deployment.md` (non-Kubernetes mappings).
- Must contain: says plainly that the project tests Kubernetes only and the mapping is derived; migrate as a separate one-off task once per version (never per task); `node.ready_grace` instead of a pre-stop hook; stop timeout covering the drain sum; ops-port health check on `/readyz`; control and ops ports not public.

### 8. CI that pushes only one package's contracts (spans both skills)

> Set up GitHub Actions OIDC so CI can push only acme.orders contracts.

- Skills: `ostrel-ops` and `ostrel-clients` (this prompt spans both; the ops side is the cluster configuration, the clients side is the workflow and `contract push`).
- References: `references/configuration.md` (`auth.control.issuers`, `registry.ownership`), `references/operations.md` (ostrel contract push, roles); on the clients side the registry/CI reference.
- Must contain: a control issuer for `https://token.actions.githubusercontent.com` with `repository` as an attribute; the push is governed by `registry.ownership`, not by a role (no matching prefix means only an admin may push); `registry.ownership` with prefix `acme.orders.` and an `allow` CEL expression on `control.repository`; the workflow's `id-token: write` permission and the audience; `ostrel contract check` then `push` from CI; no cluster mutation without confirmation.

## ostrel-clients

<!-- PLACEHOLDER: the ostrel-clients prompts are added by the part that writes that skill. -->
