# 0422. The operator prefix is refused wherever a registered Client is built

- Status: Accepted. Amends [0406](0406-an-operators-cancel-names-the-control-subject-with-a-prefix-a-client-id-may-not-have.md)
- Date: 2026-12-15

## Context

[ADR 0406](0406-an-operators-cancel-names-the-control-subject-with-a-prefix-a-client-id-may-not-have.md) refused a
Client id beginning `control:` only in `config check`, over the inline `auth.client.clients`, and said ids a
federation or a CEL expression maps from a token are unchecked. They are checked: a mapped id must name a
registered Client. The Clients that escaped the check are those of the `clients_files`: a file client
`control:olga` loaded, and its cancels read as the operator `olga`'s.

## Decision

- `ClientRegistry::load` refuses a Client id beginning `control:` (`OPERATOR_BY_PREFIX`) for every entry it
  builds, inline or from a file, so one check covers both.
- The error names the id, and for a file client the file: ``client `control:olga` in `/c/a.yaml` begins with
  `control:`, which names an operator of the control plane``.
- The `config check` violation stays, so a config with an inline offender is refused before the registry loads.
- The `DEFERRED.md` row on the prefix drops its stale premise; its question to the maintainer stands.

## Consequences

- The prefix tells an operator from a party for every Client the registry can hold.
- A registry file that names `control:...` stops a node from starting, with the file in the message.
