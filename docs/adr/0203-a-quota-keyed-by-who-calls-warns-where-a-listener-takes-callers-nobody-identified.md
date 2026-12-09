# 0203. A quota keyed by who calls warns where a Listener takes callers nobody identified

- Status: Accepted
- Date: 2026-12-09

## Context

A quota key that computes to `""` leaves the quota out of the call, and the core does exactly that. A caller nobody identified has an empty `client`, `user` and `tenant`, so a quota keyed by who calls does not limit it. The rule stays; a person should be told where it bites.

## Decision

- A key **can be empty for a caller nobody identified** when its expression names the variable `client`, `user` or `tenant`, anywhere in it (`CelCompiler::reads_caller_identity`, which reads the parsed expression, so a string literal or a variable of a macro that merely has such a name does not count). The rule never stays silent where a quota is skipped for an anonymous caller; it also warns of a key such as `client.id + request.sku`, which an anonymous caller fills with the request, because nothing static can tell the two apart. A key that names none of them (a constant, `request.*`, `op`, `now`) never warns.
- An op quota warns for each of its exposed labels and each Listener that serves the label with `require_client_auth: false`: rule `QUOTA_KEY_ANONYMOUS`, a warning, at the op's `quotas`, quotas in the op's order, labels in `expose` order, Listeners in config order. A contract push and a contract check answer it in their `warnings`, which is where every semantic warning already travels, so the shape of the answer is unchanged and the push still succeeds with the revision it would have written.
- A cluster quota applies by op glob, and which labels an op is exposed on is known only from its contract, so `ostrel config check` warns for each cluster quota whose key can be empty and each Listener with `require_client_auth: false`, whatever its labels. The warning is not raised by a push: the cluster's quotas are not in the contract.
- Nothing about a call changes.

## Consequences

An operator learns at `config check` and at a push that a per-client quota leaves anonymous callers unlimited. The shared counter for such callers is decided with user tokens.
