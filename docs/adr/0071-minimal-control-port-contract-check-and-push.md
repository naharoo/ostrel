# 0071. Minimal control port: contract check and push

- Status: Accepted
- Date: 2026-12-03

## Context

[§9.5](../spec/09-registry.md) makes `ostrel contract check` and `ostrel contract push` call the Admin API, and [§29.1](../spec/29-control-plane.md) puts those two endpoints on the control port with Control auth and roles. The M1 scope includes only these two endpoints ([M1.md](https://github.com/naharoo/ostrel/blob/07f281b12/docs/milestones/M1.md)); the rest of the control plane — the UI, the CLI, the MCP endpoint and the other Admin API endpoints — comes later.

The control port has to answer three surfaces of the same registry: the Admin API, the audit log and the problem+json errors. That leaves open where the flat `{path, code, message}` form of a check or push's problems lives, which problem type a failure answers with, what the audit log records while the Backends store no audit events, and how the control port gets the registry's check and push without a new abstraction.

## Decision

1. **The minimal control port** serves `POST /api/v1/contracts:check` and `POST /api/v1/contracts:push` and nothing else. It authenticates the bearer token with the control auth, which resolves the principal's role from `auth.control.roles`, and hands the contract to the registry's check and push ([ADR 0068](0068-contract-push-pipeline-revisions-and-schema-validation.md)). The registry's ownership rules decide who may check or push which package and who may force a push; the port does not decide ownership itself.
2. **The body** is `{ package, descriptor_set, force? }`. The descriptor set is base64 in a JSON body and binary in a multipart body; a multipart body names the fields `package`, `descriptor_set` and `force`. The body is read only after the bearer token is verified, and never exceeds 16 MiB.
3. **The problems of a check or push** are flat elements of an element path, a wire code and a message. The mapping lives in `ostrel-registry` next to the pipeline that produces them (`ContractProblem`, `PipelineError::kind`, `PipelineError::problems`, `PipelineError::warnings`), because the pipeline's steps know which rule code each of their problems has; the wire codes of the steps' own problems sit next to the codes of the semantic and breaking-change rules. This **amends [ADR 0068](0068-contract-push-pipeline-revisions-and-schema-validation.md)**, which left the flat form to the control plane: the control plane only renders it.
4. **The answers.** An accepted check or push answers `200` with `{ ok, revision?, content_hash, errors, warnings, diff_summary }`; a check writes no revision, so it has none. A rejected contract answers `422` with problem+json carrying the same `errors` and `warnings`; an ownership denial answers `403`, a conflict `409`, an unreadable body `400`, an unreadable content type `415`, a body over the limit `413`, an unknown path `404` and a wrong method `405`. Every problem+json answer names its problem type as `urn:ostrel:control:<kind>`, its title, its status, a detail and `ok: false`. A missing or invalid bearer token answers `401` with `WWW-Authenticate: Bearer`.
5. **The audit log** is the always-on log line with the target `ostrel::audit`; the Backends store no audit events yet, so `append_audit` is not called. The line carries the action, the surface, the subject, the peer's address, the target, the outcome and the details. An accepted push is `contract.pushed`, a push that asked for `force` is `contract.pushed_forced`, an ownership denial is `contract.ownership_denied` and a token that grants no role is `control.denied`.
6. **The check and push are plain functions.** `ContractCheck` and `ContractPush` wrap a closure that answers with the registry's report, so the composition root binds the registry's pipeline to the port without a new trait: the only traits that abstract over an implementation are the `Backend`, `Clock` and `KeyProvider` ports.
7. **The OAuth routes stay where they are.** The composition root merges the OAuth router with the Admin API's router; the control port does not move them.
8. **The peer's address** is the connection's address. The control port's trusted proxies are not applied yet, so a proxy in front of the port is the address the audit line names.

## Consequences

- The control port answers contract checks and pushes only; the CLI and the UI of the contract pages come with the rest of the control plane and call these two endpoints.
- The registry owns the wire codes of its problems; a new rule code is a change in `ostrel-registry`, and the Admin API shows it unchanged.
- The audit events of the other surfaces (`contract.deleted`, `call.cancelled`, `payload.viewed`, …) arrive with the endpoints that cause them.
- The audit line names the proxy's address while the control port's trusted proxies are not applied; the audit events of a proxied control port therefore name the proxy until that is closed.

## Alternatives considered

- **Keeping the flat problem form in the control port.** Rejected: the control plane would then have to know every step's rule code, and the CLI would need a second mapping of the same problems.
- **A trait for the check and push.** Rejected: the port would abstract over something with one implementation; a closure carries the same seam without a new trait.
- **Writing the audit events into the Backend.** Rejected: no Backend stores audit events yet; the always-on log line is the spec's other sink.
