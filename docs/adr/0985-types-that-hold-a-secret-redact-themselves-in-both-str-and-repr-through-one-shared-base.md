# 0985. Types that hold a secret redact themselves in both str and repr through one shared base

- Status: Accepted
- Date: 2026-12-20

## Context

Rust's `Debug` for a secret prints a placeholder. Python has two spellings, `__str__` and `__repr__`, and a log line, a traceback and a dataclass `repr` each reach for a different one, so redacting one leaks through the other.

## Decision

`ostrel.secret.Redacted` is the base of every type that holds a secret (an access token, a private-key assertion). It defines `__str__` and `__repr__` to the same placeholder and is the only place that does. A test per secret-bearing type asserts both spellings and that the value never appears. Maps and collections that go on the wire or are shown are sorted explicitly (`by_name`, `op_key`), because Rust's `BTreeMap` order is part of what a peer sees.

## Consequences

A new secret type inherits the behaviour instead of repeating it. A dataclass that holds a secret field must declare the field with `repr=False` as well, since a generated `repr` bypasses the base.
