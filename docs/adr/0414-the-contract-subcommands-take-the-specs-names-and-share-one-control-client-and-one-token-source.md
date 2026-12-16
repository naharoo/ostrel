# 0414. The contract subcommands take the spec's names and share one control client and one token source

- Status: Accepted. Amends [0082](0082-the-binary-and-what-a-node-does-to-start-and-to-stop.md) where it names `--control` and `OSTREL_CONTROL_TOKEN`. Amended by [0429](0429-a-list-stops-at-a-repeated-cursor-and-at-a-bound-of-pages-a-dot-name-is-refused-and-the-flags-stay-global.md)
- Date: 2026-12-15

## Context

[§29.4](../spec/29-control-plane.md) and [§9.5](../spec/09-registry.md) name the options of `ostrel contract check|push` and of `ostrel ctl`: `--server` or `OSTREL_CONTROL_URL`, a bearer token in `OSTREL_TOKEN`, `-I` for the include paths of `.proto` sources and `--descriptor-set` for a prebuilt set. [ADR 0082](0082-the-binary-and-what-a-node-does-to-start-and-to-stop.md) built `--control`, `--proto-path` and `OSTREL_CONTROL_TOKEN` before the Admin API existed. `ostrel ctl` and `ostrel contract` call the same API and must not each carry their own client, their own reading of the token, or their own wording of "the control plane cannot be reached".

## Decision

- **The spec's names, with no alias.** `--control`, `--proto-path` and `OSTREL_CONTROL_TOKEN` are gone and are refused as unknown arguments; the version is 0.1.0 and nothing is released. `--server` is a global flag. `OSTREL_CONTROL_URL` names the control plane when the flag does not, the flag winning. Neither, with no `--offline`, fails before any file is read, naming both. `-I <dir>` is repeatable; `--descriptor-set <file>` names a prebuilt set and stands in for the positional files. A positional file that is not `.proto` is still read as a descriptor set, so a set can be given either way and never together with sources.
- **One token source.** `TokenSource` is the seam the commands ask for the bearer token; its one implementation, `EnvironmentToken`, reads `OSTREL_TOKEN` through the injected `SecretSource`, so that a test sets no process variable. An empty or non-text value is no token. The login cache of a later stage is a second implementation. `Token` prints as `Token(<redacted>)` under `Debug`, and is read as text in one place only, the header of a request.
- **One control client.** `ControlClient` sends a method, a path, a query and an optional JSON body with the bearer token and returns the status and the JSON body. A problem is an answer, left to the command to explain. Nothing it reports holds the token: an unreachable control plane is named by the URL asked, and an answer that is not JSON by its status and text. A server that is not an `http://` or `https://` URL is refused by name before any request.

## Consequences

Every caller of the old names changes in the commit that renames them (tests, the e2e harness, the binary tests). A later stage adds the login cache beside `EnvironmentToken` without touching a command. A command given a token source that finds nothing says which variable to set.

## Alternatives considered

- Keeping the old names as aliases: refused, as nothing is released and an alias is a second name for each of three things to document and test.
- `clap`'s `env` attribute for the URL and the token: refused, because it reads the process environment where the tests inject theirs.
