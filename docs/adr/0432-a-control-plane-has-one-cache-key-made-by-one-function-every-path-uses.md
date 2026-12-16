# 0432. A control plane has one cache key, made by one function every path uses

- Status: Accepted. Amends [0418](0418-the-login-of-the-cli-is-cached-per-control-plane-in-a-private-file-that-is-written-whole-and-never-read-when-others-can-read-it.md)
- Date: 2026-12-15

## Context

[ADR 0418](0418-the-login-of-the-cli-is-cached-per-control-plane-in-a-private-file-that-is-written-whole-and-never-read-when-others-can-read-it.md) said `https://x/` and `https://x` are one entry, but only the write and the removal trimmed the slash: a lookup with the raw URL missed, so a login written for `--server https://x/` was never found and never refreshed.

## Decision

`CredentialStore` names an entry through one function: the scheme and the host in lower case, the default port of the scheme dropped, the trailing slashes dropped, a non-default port and a path kept. Store, lookup (and so the refresh and the chain) and removal all call it, so no caller can reach the file with another spelling. A string that is not a URL is only stripped of trailing slashes.

## Consequences

`https://x/`, `https://x` and `HTTPS://X:443/` are one entry; `https://x:8443` and `https://x/ctl` are others. A file written before has the same keys for the URLs people wrote without a slash.

## Alternatives considered

- Normalising once in `server_from`: refused, because the store would still trust every caller to do it.
