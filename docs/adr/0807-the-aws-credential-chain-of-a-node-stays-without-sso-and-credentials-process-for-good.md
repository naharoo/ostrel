# 0807. The AWS credential chain of a node stays without SSO and credentials-process for good

- Status: Accepted
- Date: 2026-12-19

## Context

`aws-config` is built without its `sso` and `credentials-process` features: a node reads the environment, EKS Pod Identity and IRSA, as [§27.3](../spec/27-payload-encryption.md) asks, and an AWS profile that needs SSO or an external process does not work.

## Decision

- The two features stay off, permanently. A node is a server process: its credentials come from the platform that runs it (Pod Identity, IRSA, the environment), never from an interactive sign-in or an external helper program, which a server process would have to be able to run and trust.
- An operator who needs a different source fetches the credentials themselves and gives them to the node as the environment. The row is deleted.

## Consequences

A smaller dependency tree and no code path that executes an external program from a credentials file. An operator with an SSO-only profile cannot point a node at it.

## Alternatives considered

- Enabling the features "if an operator asks": it adds two paths that start a browser flow or a subprocess in a server, which is a larger surface than the convenience warrants.
