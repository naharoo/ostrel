# 0415. `ostrel ctl` prints an answer in three outputs and leaves with a code of its own for an unconfirmed write

- Status: Accepted
- Date: 2026-12-15

## Context

[§29.4](../spec/29-control-plane.md) gives `ostrel ctl` the outputs `table`, `json` and `yaml` and says nothing of what each prints, of how a list that spans pages is printed, or of what the process leaves with. The Admin API answers a list as `{"items", "next"}` ([ADR 0366](0366-admin-api-answers-are-camel-case-lists-are-items-and-next.md)) and a write the Backend may have applied as a 503 of type `urn:ostrel:control:unconfirmed` ([ADR 0402](0402-a-write-the-backend-may-have-applied-is-unconfirmed-and-never-denied.md)). The binary leaves with 0 or 1, and clap leaves with 2 for a command line it cannot read.

## Decision

- **A list is one array.** Without `--limit` a list follows `next` to the last page, asking pages of 500, and prints the items of every page as one array. With `--limit n` (1 to 500) it asks one page of `n` and prints that page's items; it does not follow `next`.
- **`json` is the answer pretty-printed**, a list being its items as one array. **`yaml` is the same document in block YAML**, written by a small emitter of the crate (no YAML serialiser is a dependency of the binary): a string is plain only if it starts with a letter and holds letters, digits and `_ . / -`, and is not `true`, `false`, `null`, `yes`, `no`, `on`, `off`, `y` or `n`; every other string is double-quoted in JSON's escapes.
- **`table` is one definition of columns per resource.** A time is RFC 3339 in UTC, with microseconds only where there are some; a duration is written in the unit suffixes of the config grammar, to the millisecond; an absent or null member is `-`. A single object (`get`) is a line per member, a name ending `UnixUs` shown as a time and any other ending `Us` as a duration; `config get` prints the document as it was served, on one line.
- **Exit codes**: 0 for an answer; 1 for every failure (a problem, no server, no token, an unreachable control plane, an answer that cannot be read); 2 is clap's for a command line it cannot read; **3 for a write the Backend may have applied**, which also prints that it may have been applied and that the state is to be read before the write is repeated. Nothing else leaves with 3, so a script can tell "refused" from "unknown".
- **A problem is printed on the error stream** as `<title> (<status>): <detail>`; a 401 adds that the caller is to log in or set `OSTREL_TOKEN`; a 403 prints the detail, which names the role the route needs. An error status that is not a problem is printed whole. The output stream holds an answer or nothing.

## Consequences

A script reads the exit code to tell an unconfirmed write from a refused one. A list the cluster pages in thousands is gathered in memory before it prints. A resource with no column definition cannot be shown as a table until one is written.

## Alternatives considered

- Printing each page as it arrives: refused, because `json` and `yaml` must be one document.
- Exit 1 for an unconfirmed write: refused, because a script would repeat a write it was told nothing about.
