# 0261. A listener that takes no client auth and no user auth is a structural violation

- Status: Accepted. Amends [0047](0047-config-structural-validation.md). Amended by [0271](0271-a-listener-that-takes-user-auth-alone-needs-a-user-issuer-the-config-names.md): a listener that takes user auth alone also needs a user issuer
- Date: 2026-12-13

## Context

A listener with `require_client_auth: false` tells its callers apart by a user token alone ([§24](../spec/24-edge-http.md) table, [§23.1](../spec/23-edge-grpc.md)): the client identity there is anonymous. With `accept_user_auth: false` as well ([0260](0260-a-listener-that-accepts-no-user-auth-refuses-a-user-token-before-verifying-it.md)), no call could ever authenticate on it: every call would be refused, whatever it carried. The node would start and serve nothing, and the mistake would surface at rollout. It is the same shape of mistake as [0201](0201-a-client-auth-listener-without-an-auth-client-section-is-a-structural-violation.md), and it is a deliberate-hole listener's own configuration, so it is judged beside the rule that lets that listener exist at all.

## Decision

`ClusterConfig::validate` reports, for every listener with `require_client_auth: false` and `accept_user_auth: false`, a violation at `listeners[N].accept_user_auth` of kind `NothingCouldAuthenticate`, in listener order, beside the other violations of the listeners. The key is the one an operator changes to fix it (the other fix, `require_client_auth: true`, is named in the message). The rule has one home, `ostrel-config`'s validation, so `config check` and the node's startup agree.

## Consequences

- Every config that has a listener without client auth sets `accept_user_auth` true, which is its default.
- A listener cannot be a deliberate hole that also admits nothing; the hole of [0203](0203-a-quota-keyed-by-who-calls-warns-where-a-listener-takes-callers-nobody-identified.md) stays a listener's explicit choice, not a result of two flags cancelling.
