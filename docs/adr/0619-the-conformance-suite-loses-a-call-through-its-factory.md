# 0619. The conformance suite loses a call through its factory

- Status: Accepted
- Date: 2026-12-17

## Context

An `IN_FLIGHT` Dedup Record whose call is gone is a state no sequence of port calls makes: only a failover that lost a write does. F408 to F410 need it.

## Decision

`BackendFactory::lose_call(backend, call_id)` loses the record of a call and nothing else, as such a failover would. Its default answers an error, so a test that needs it fails on a factory that cannot and never passes without having lost the call. The memory Backend (`MemoryBackend::lose_call`), the Redis Backend (`RedisBackend::lose_call`, behind `test-clock`) and the factory of the metered Backend implement it.

## Consequences

Two methods exist in the adapters for tests only; each says so.
