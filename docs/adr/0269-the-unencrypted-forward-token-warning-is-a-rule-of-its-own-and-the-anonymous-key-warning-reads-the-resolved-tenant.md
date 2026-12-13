# 0269. The unencrypted forward_token warning is a rule of its own, and the anonymous-key warning reads the resolved tenant

- Status: Accepted. Amends [0203](0203-a-quota-keyed-by-who-calls-warns-where-a-listener-takes-callers-nobody-identified.md)
- Date: 2026-12-13

## Context

`forward_token` now stores the raw user token in the Backend until the call ends ([ADR 0267](0267-a-forwarded-token-is-a-field-of-the-call-record-of-its-own-and-the-backend-deletes-it-when-the-call-becomes-terminal.md)), and the encryption of that field belongs to M7. `forward_token` is a live contract option while the encryption provider is restart-only cluster config. The existing `TOKEN_FORWARD` rule warns of a different cause: no listener that serves the op can produce a user token.

[ADR 0203](0203-a-quota-keyed-by-who-calls-warns-where-a-listener-takes-callers-nobody-identified.md) classified a quota key for a caller nobody identified assuming the tenant of that caller is `""`, which is only what the default `tenancy.tenant` gives.

## Decision

**`FORWARD_TOKEN_UNENCRYPTED`** is a warning rule of its own, never merged into `TOKEN_FORWARD`, raised for an op whose effective `forward_token` is true while `crypto.payload_encryption.provider` is `none`. It is raised in three places, from one rule:

- a contract push or check warns of an op that newly forwards its token: an op that already forwarded it in the latest revision is left out, so a push of an unrelated change repeats nothing;
- the offline contract check reads the provider from the config;
- a node logs one warning per op at startup, for every loaded valid op that forwards its token, by op id.

`ContractRules` is told whether a provider is configured; until told, a cluster is taken to have none, the side that warns.

**The anonymous-key warning reads a resolved tenant.** The composition root evaluates the compiled `tenancy.tenant` once with an empty client and user and passes the result to the rule and to `config check`. A key is classified with that tenant. Where the expression does not resolve for such a caller, no such caller is admitted (admission would reject it with `TENANT_UNRESOLVED`), so there is no quota behaviour to warn of and the warning is left out.

## Consequences

- Neither forward-token rule can mask the other; each has a case that fires it alone and one where both fire.
- A cluster whose `tenancy.tenant` gives an unidentified caller a non-empty tenant no longer gets a warning for a quota keyed by `tenant`, and gets the right one for a key that then fails.
- A push cannot warn of an op whose predecessor revision was invalid and unreadable; it warns of it as newly forwarding.
- The startup warning is wired at one line of the composition root, which no node-level test reaches: the list of ops and the log line are tested apart. This is recorded in the report of the stage.
