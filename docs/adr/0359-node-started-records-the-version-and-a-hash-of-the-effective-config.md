# 0359. `node.started` records the version and a hash of the effective config

- Status: Superseded by [0380](0380-the-config-hash-is-the-sha-256-of-the-canonical-rendering-of-the-effective-config.md)
- Date: 2026-12-14

## Context

[§28.4](../spec/28-observability.md) lists `node.started (version, config hash)` without saying what is hashed. Two nodes of one cluster should agree, and no secret may be recoverable from the record.

## Decision

The hash is the SHA-256 of the pretty `Debug` rendering of the parsed cluster config with every default applied, written `sha256:` and 64 hex digits. The config holds references to secrets (`env:`, `file:`) and never their values (`SecretRef` refuses an inline one), and its sections keep their order, so two nodes started from one config share the hash and the record holds nothing that recovers a secret. The record is written once the node's Backend answers and its lease is taken, with the node id as its target and the surface `node`.

## Consequences

An operator compares the hash across nodes to find one started on a different config. The hash changes when a binary adds a config field, which is also a different config.

## Alternatives considered

Hashing the file's bytes: rejected, comments and key order would make two equal configs differ, and an environment-substituted file would hash differently from the config the node runs on.
