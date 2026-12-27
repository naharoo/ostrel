# 1502. The slot count is 1024 and does not change

- Status: Accepted
- Date: 2026-12-27

## Context

The slot count fixes how finely the key space can be spread over shards and how many bits of a call id it takes.

## Decision

`SLOT_COUNT` is 1024. A Backend has between 1 and 1024 shards. The count is a constant of the layout, not a setting: changing it is a new layout.

## Consequences

Ten bits are enough for a hundred shards with ten slots each, and leave the rest of the call id random. A change of the count means a new layout and a migration.

## Alternatives considered

4096 slots were rejected: two more bits of a call id for a spread no deployment needs.
