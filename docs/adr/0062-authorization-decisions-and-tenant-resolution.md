# 0062. Authorization decisions and tenant resolution

- Status: Proposed
- Date: 2026-12-03

## Context

Spec [§25.7](../spec/25-auth.md) defines three authorization rules per op, `authz.call`, `authz.serve` and `authz.cancel`, each a CEL bool expression that falls back to `auth.authz.default_call`, `default_serve` and `default_cancel` when the contract sets none. Defaults deny calls and registrations, and allow cancel by the creating client or the same non-empty dedup scope ([§17.2](../spec/17-cancellation-detach-attach.md), [ADR 0038](0038-attach-and-cancel-by-creating-client.md)). Attach and `GetCall` use a fixed rule of the same shape, independent of `authz.cancel` ([§17.4](../spec/17-cancellation-detach-attach.md)). An evaluation error in an authorization rule denies ([§25.6.3](../spec/25-auth.md)). [§14.3](../spec/14-idempotency-dedup.md) adds that attach and cancel by **anonymous** callers are denied. The tenant is resolved per call by `tenancy.tenant` ([§25.5](../spec/25-auth.md)); an evaluation error there rejects with `INVALID_ARGUMENT`.

Which rule text applies to an op is already resolved by the registry: the effective Op Policy's `authz` fields carry the expression and its source layer, built-in defaults coming from `AuthzDefaults` and the cluster layer from `auth.authz` ([ADR 0048](0048-op-policy-model-layer-merge-and-caps.md)). `ostrel-auth` cannot depend on `ostrel-registry`. CEL compilation, checking and evaluation live in `ostrel-auth` ([ADR 0044](0044-cel-library-and-compile-time-checking.md)).

## Decision

**Who does what.** The registry chooses the rule; `ostrel-auth` compiles and evaluates it (module `authz`). There is no second fallback in `ostrel-auth`.

- `CallRule`, `ServeRule` and `CancelRule` each wrap a `CompiledExpression<bool>` of their own CEL environment, so a rule cannot be evaluated with another rule's variables. Each has `compile_config` (a config expression) and `compile_contract` (a contract expression: checked, then probed with the default request). `CallRule::compile_contract` takes the op's request message descriptor; `CallRule::compile_config` compiles without one, so `auth.authz.default_call` cannot reference `request` and evaluates with the request of any op.
- `AuthzDefaultRules::compile` compiles the three `auth.authz` defaults at config load and rejects an invalid one with `AuthzDefaultsError::{Call, Serve, Cancel}`, whose message starts with the config key. It reports the first invalid key.
- The registry compiles an op's rules at contract push: a rule whose source layer is the contract is compiled with `compile_contract`; a rule sourced from the built-in or cluster layer reuses the matching rule of `AuthzDefaultRules`, compiled once. Core evaluates the rules (admission, registration, cancel). Wiring both is left to the work packages that build the policy snapshot and the push path.

**Fail closed.** Each rule's `authorize` returns `AuthzDecision::Allow` only when the expression evaluated to `true`. Otherwise it returns `AuthzDecision::Deny(Denial)`: `RuleNotSatisfied` for `false`, `EvaluationFailed(EvaluationError)` for every evaluation error (missing value, runtime failure, non-bool result, cost limit, timeout, request of another type). Every denial maps to `REJECTED/PERMISSION_DENIED`. `ostrel-auth` does not log; the caller logs `EvaluationFailed` at WARN with the call id and the rule's `source()`.

**Anonymous callers.** [SD] A caller is anonymous when it has neither a client id nor a dedup scope. An anonymous caller is denied attach and cancel (`Denial::AnonymousCaller`) before any rule is evaluated, so not even an `authz.cancel: "true"` lets it cancel. [§14.3](../spec/14-idempotency-dedup.md) calls an empty *scope* anonymous, but the creating-client rule of [§17.2](../spec/17-cancellation-detach-attach.md) and [§17.4](../spec/17-cancellation-detach-attach.md) grants a caller with a client id and an empty scope; reading anonymous as "no scope" would contradict that rule. The guard only removes grants, so it never weakens a rule.

**The attach rule is code, not CEL.** `authorize_attach` implements the fixed rule directly: the anonymous guard, then the creating client (non-empty `client.id` equal to `call.client_id`) or the same non-empty scope, else `Denial::NotCreatingClientNorSameScope`. It has no configuration and no way to fail. The built-in `default_cancel` text stays in `ostrel-config` as the single home of that config default; a unit test checks over a matrix of identities that the attach rule and the built-in cancel rule grant the same parties.

**Control-plane cancel.** Operators and admins bypass `authz.cancel` on the control plane. That path does not call `CancelRule`; the bypass belongs to the control plane's role check.

**Tenant.** `TenantExpression::compile` compiles `tenancy.tenant` at config load (`TenancyError`, message prefixed `tenancy.tenant:`). `resolve` returns the tenant, `""` included, or `TenantUnresolved(EvaluationError)`, which rejects the call with `REJECTED/INVALID_ARGUMENT`. The default expression stays in `ostrel-config`.

## Consequences

- A typo or a missing attribute in a rule can only deny, never grant; the typed `Denial` tells logs and tests why.
- An invalid `auth.authz` default or `tenancy.tenant` stops config load with the offending key.
- Contract rules are checked against the op's request type at push; defaults are compiled once and shared by every op without a contract rule.
- Changing the attach rule means changing code, not config, as the spec requires; the matrix test fails if the attach rule and the built-in cancel default drift apart.
