# 0030. Protobuf extension numbers

- Status: Accepted
- Date: 2026-12-03

## Context

Ostrel's custom IDL options (L13 in [0003](0003-idl-and-contracts.md)) are protobuf extensions and need field numbers. The internal-use range is free to use but may collide with other private extensions; the protobuf global extension registry gives unique numbers but is a public commitment.

## Decision

Keep extension numbers 50100 and 50101 (internal-use range) through all pre-1.0 development. Request numbers from the protobuf global extension registry only when a public 1.0 release is planned, together with an ADR for the dual-number migration described in the spec.

## Consequences

- No external process is needed before 1.0.
- Users combining Ostrel options with other private extensions in the 50100–50101 numbers could collide before 1.0.
- A 1.0 release carries a migration step for existing contracts.
