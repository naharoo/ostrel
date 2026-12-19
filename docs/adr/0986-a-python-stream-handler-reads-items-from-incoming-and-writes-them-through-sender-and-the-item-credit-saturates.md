# 0986. A Python stream handler reads items from Incoming and writes them through Sender, and the item credit saturates at the largest value of the wire

- Status: Accepted
- Date: 2026-12-20

## Context

A streaming handler in Rust holds a receiver and a sender backed by a port and a `Credit`. Rust counts items in `u64` and grants in `u32`, and saturates differently for each. Python integers do not overflow.

## Decision

`Incoming[T]` has `next` and async iteration; an item that cannot be decoded raises `IncomingError` with the fault `UNDECODABLE` at its place. `Sender[T]` raises `ItemSendError` (`STOPPED`, `ITEM_TOO_LARGE`, `TOO_MANY_ITEMS`). `ItemCredit` saturates at 2**64-1 for both counters. A stopped or out-of-order read error is not an answer: it propagates and the attempt is a panic, while an undecodable item is reported `Undeclared`. A violation or a finished stream ignores later items and half closes.

## Consequences

The saturation ceiling differs from Rust for a grant, which Rust caps at the `u32` of the wire; the node refuses a larger grant either way, so no stream behaves differently in practice. If the node ever sends a grant above `u32` the ceiling is the place to change.
