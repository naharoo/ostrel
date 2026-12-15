# 0441. The credentials directory is checked like the file, its staged file is named by chance, and a relative XDG_CONFIG_HOME is ignored

- Status: Accepted. Amends [0418](0418-the-login-of-the-cli-is-cached-per-control-plane-in-a-private-file-that-is-written-whole-and-never-read-when-others-can-read-it.md)
- Date: 2026-12-15

## Context

[ADR 0418](0418-the-login-of-the-cli-is-cached-per-control-plane-in-a-private-file-that-is-written-whole-and-never-read-when-others-can-read-it.md) said a 0700 directory, which held only for a directory the CLI had created: an existing `ostrel/` directory with 0755 or of another user was accepted, the staged file's name was the process id and a counter, a relative `XDG_CONFIG_HOME` put the file under the working directory, and the unix-only code did not compile elsewhere.

## Decision

- An existing directory that others can enter (any bit of `0o077`) is refused on every read and write with ``the credentials directory `<dir>` is accessible to others (mode <mode>): run `chmod 700 <dir>` ``; one owned by another user (its owner is not the owner of the file just created in it) is refused on a write with ``the credentials directory `<dir>` is not owned by you: refusing to keep logins in it`` and leaves nothing in it.
- The staged file is `.credentials.<32 hex of a random UUID>.tmp`.
- A relative `XDG_CONFIG_HOME` is ignored, as the XDG Base Directory specification says; `HOME` is then used, or there is no place for the file.
- The unix-only calls sit behind two functions per platform. Off unix the file is created with create-new and renamed over, and no mode or owner is read: it guarantees nothing about who can read the file beyond the account's own directory. That fallback has not been compiled for a non-unix target in this change.
- The directory is not synced after the rename: a crash can lose a rename, which costs one login.

## Consequences

A shared `XDG_CONFIG_HOME` such as `/tmp` is refused unless the CLI's own subdirectory is private and ours.

## Alternatives considered

- A `libc` dependency to read the effective user id: refused, no new dependency; the owner of a file just created is the user.
