# 0418. The login of the CLI is cached per control plane in a private file that is written whole and never read when others can read it

- Status: Accepted. Amended by [0432](0432-a-control-plane-has-one-cache-key-made-by-one-function-every-path-uses.md), [0435](0435-a-login-records-the-issuer-that-issued-it-and-a-refresh-goes-only-to-that-issuer.md), [0441](0441-the-credentials-directory-is-checked-like-the-file-its-staged-file-is-named-by-chance-and-a-relative-xdg-config-home-is-ignored.md)
- Date: 2026-12-15

## Context

[§25.4](../spec/25-auth.md) has the CLI cache the token in `~/.config/ostrel/credentials.json` (0600). One person operates several clusters. The file holds a bearer token and possibly a refresh token.

## Decision

- **The path** is `$XDG_CONFIG_HOME/ostrel/credentials.json` when `XDG_CONFIG_HOME` is set and not empty, else `$HOME/.config/ostrel/credentials.json`. A process with neither has no place for the credentials: `login` and `logout` refuse with `no place for the credentials: set `XDG_CONFIG_HOME` or `HOME``, and a command that asks for a token finds no cached one.
- **The format** is `{"servers": {"<url>": {"accessToken", "expiresAtUnix", "refreshToken"?}}}`, the URL being the control plane without a trailing slash, so that two clusters live in one file and `https://x/` and `https://x` are one entry.
- **The file is 0600 in a directory created 0700**, and is **written whole**: a new file is created beside it (`create_new`, 0600, so private from its first byte), written, synced and renamed over the old, so a reader never sees half a file and nobody else can read a token between creation and a later `chmod`. A half-written file is removed when the write fails.
- **A file that others can read or write (any of the 0077 bits) is refused**, when read and so when changed, with `the credentials file `<path>` is accessible to others (mode <octal>): run `chmod 600 <path>``. It is never read, never written over and never repaired by the CLI. `login` finds this out before it asks anyone.
- **A file that is not the format** is refused with its position (`line L, column C`) and never with a quotation of its content, which holds tokens.
- Every change reads the whole file and writes it whole; two logins finishing at the same moment may lose one, the last to finish winning. That is accepted: a person logs in to one cluster at a time.
- The path comes from the process's environment through the same seam as every other variable of the binary, so a test points it at a temporary directory and never at the real home.

## Consequences

A copied or backed-up file keeps its mode; one restored with a wider mode stops working until the person narrows it. The CLI never needs to know the operating system's keychain.

## Alternatives considered

- `chmod` after writing: refused, because the file is readable between the write and the `chmod`.
- Narrowing a wide file ourselves: refused, because a wide file may have been read already and the person should know.
