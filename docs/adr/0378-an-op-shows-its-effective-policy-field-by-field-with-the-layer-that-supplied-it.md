# 0378. An op shows its effective policy field by field with the layer that supplied it

- Status: Accepted
- Date: 2026-12-14

## Context

`GET /ops/{op}` must show the effective policy with the source layer of every field ([§29.1](../spec/29-control-plane.md)). `EffectiveOpPolicy::field_sources()` lists each `PolicyField` with its `SourceLayer`; the values live in typed fields.

## Decision

One exhaustive `match` over `PolicyField` renders the value of each field as JSON, so a field added to the policy does not compile until this answer shows it. The answer's `policy.fields` is an object keyed by `PolicyField::path()` with `{"value", "source"}`, the source being `builtin`, `cluster`, `service`, `op` or `group_override`. Durations are the text of `ConfigDuration` (`5s`), sizes are bytes, enums are their proto names, an unset optional is `null`, and an op's own quotas are listed with every member. The per-group limits are `policy.groupMaxInFlight`, keyed by group, each with its own source. A test fails when the answer lacks a field of `PolicyField::ALL`.

The ops are assembled by `ostrel_core::op_listing` from the node's latest revisions and the Backend's `members`; `LoadedOp` carries the exchange pattern of its rpc and `OpValidity::invalid_reason_texts` lists why an op is invalid, so an op whose options do not read is listed as invalid without a policy. `GET /ops` shows pattern, dispatch, delivery, validity, expose and the live group and registration counts; `GET /ops/{op}` adds the policy, the reasons and the groups. The op id's `/` is percent-encoded in the path.

## Consequences

The registrations of an op are read from `/registrations?op=`, not repeated in the op. A page of ops asks the Backend for the members of its own ops only.
