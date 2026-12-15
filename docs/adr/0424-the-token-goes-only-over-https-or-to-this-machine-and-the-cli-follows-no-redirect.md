# 0424. The token goes only over https or to this machine, and the CLI follows no redirect

- Status: Accepted
- Date: 2026-12-15

## Context

`ControlClient` accepted any `http://` URL and attached the bearer token to every request, and its HTTP client
followed up to ten redirects. An admin token for `http://ostrel.prod:7790` crossed the network in clear text, and
a server that answered `307` could send the request on. The login of `ostrel ctl` already refused an issuer that
was neither https nor this machine, but only for the issuer's own endpoints.

## Decision

- A server URL is secure when it is `https://`, or `http://` to `localhost` or a loopback address. Any other
  `http://` URL is refused before any request with an error that names the flag: ``the server `http://h` is not
  https and not on this machine: refusing to send the token over a connection others can read; give
  --insecure-http to allow it``.
- `--insecure-http`, a flag beside `--server`, allows plain http to another machine. It applies to `ostrel ctl`
  (the control plane, the issuer and every endpoint the issuer's discovery names), to `ostrel ctl login` and to
  `ostrel contract`.
- No client follows a redirect (policy `none`). An answer with a `3xx` status and a `Location` is an error that
  names the host (and port) it points at; nothing is sent there. A test with a scripted second server shows it
  receives no request.
- Every answer of the issuer is read in at most 1 MiB; a larger one is refused.

## Consequences

- A token cannot travel in clear text, or to a host the operator did not name, unless the operator says so.
- A control plane that sits behind a redirecting proxy is reached by its final URL.
