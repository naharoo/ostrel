# 1509. The ShardableBackend trait is what a shard adds to a Backend

- Status: Accepted
- Date: 2026-12-28

## Context

The router needs operations no single Backend offers: reserve, confirm and release quota, count and take group places, keep and spend credits, replay a claim.

## Decision

`ShardableBackend` extends `Backend` with those operations and nothing else. The router is generic over it; adapters implement it with their own atomicity and never decide retries, timeouts or which shard to ask.

## Consequences

An adapter implements the trait once and the conformance suite runs unchanged at one and at four shards.
