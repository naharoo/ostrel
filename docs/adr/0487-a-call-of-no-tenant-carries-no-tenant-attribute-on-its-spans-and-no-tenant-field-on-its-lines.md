# 0487. A call of no tenant carries no tenant attribute on its spans and no tenant field on its lines

- Status: Accepted
- Date: 2026-12-15

## Context

A call whose client and user name no tenant has the empty tenant. With `logs.include_tenant` the spans exported
`ostrel.tenant = ""` and the lines wrote `tenant=""`: a value that says nothing, which a backend of traces or
logs then indexes as a tenant of its own.

## Decision

- A span carries `ostrel.tenant` only where the call has a tenant, whether the span is the admission's or one a call's
  end describes. A log line carries `tenant` only where the call has one. The config option still gates both.
- The acceptance scenario that checked the exact attribute set of the node's spans for a call without a tenant no
  longer lists `ostrel.tenant`; a test of the admission span and one of the ended spans show a call with a tenant
  still carries it.

## Consequences

- A consumer that read the empty string as "no tenant" reads the attribute's absence instead.
