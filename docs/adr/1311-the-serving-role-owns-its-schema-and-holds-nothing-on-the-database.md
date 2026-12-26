# 1311. The serving role owns its schema and holds nothing on the database

- Status: Accepted
- Date: 2026-12-24

## Context

A node should run with the least privilege that works.

## Decision

The adapter is written and tested to run as a role that owns its schema and has no `CREATE` on the database: an administrator creates the schema `AUTHORIZATION` that role, and `migrate` then only creates objects inside it. The conformance suite has a variant that runs as exactly that role. Extensions and objects outside the schema are not used.

## Consequences

An operator who lets the role create its own schema may do so; the adapter makes it only when missing.

## Alternatives considered

Requiring database-level `CREATE`: simpler to operate, wider than needed.
