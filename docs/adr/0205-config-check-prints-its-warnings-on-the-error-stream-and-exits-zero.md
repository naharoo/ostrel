# 0205. `config check` prints its warnings on the error stream and exits zero

- Status: Accepted
- Date: 2026-12-09

## Context

`ostrel config check` answered one line on success. The warning of [0203](0203-a-quota-keyed-by-who-calls-warns-where-a-listener-takes-callers-nobody-identified.md) is accepted configuration, so it can be neither an error nor silent.

## Decision

A config that holds answers its line on the output stream as before, and each warning on the error stream, one per line, as `warning: <path>: <code>: <message>`, the shape the contract subcommands print theirs in. The exit code is zero. `CheckedConfig` carries the warnings, so `serve` could print them too; it does not yet.

## Consequences

A pipeline that reads the output stream is unchanged, and a person sees the warning.
