# 0438. A login says which server the token is for and which issuer is asked, before the code

- Status: Accepted. Amends [0416](0416-the-control-port-tells-anyone-the-issuer-and-the-client-id-the-cli-logs-in-with.md)
- Date: 2026-12-15

## Context

A login prints only a URL and a code. The issuer and the client id come from whatever control plane `--server` names, and that control plane can be anyone: a hostile `--server`, pasted from a command, can name the real corporate issuer and the real client id of the cluster. The person then approves on the genuine page, which shows the real client, and the CLI presents the resulting token to the hostile server on every command, which can replay it to the real control plane.

## Decision

Before the code is shown, and before the device endpoint is asked, `login` prints on the error stream `Logging in to <server> through <issuer>`, both escaped like every text the terminal shows, so that the person can stop.

## Consequences

The risk is **inherent** to a public client whose issuer is named by the server it will be used against: nothing in the exchange proves the server is the one the person meant, and a hostile `--server` that names the real issuer is not detected. The line makes the pairing visible at the one moment the person can still refuse; it does not prevent it. A person who is told to log in to a server they do not recognise is the only defence. The cache then keeps the token under that server only, and a refresh goes only to the issuer recorded with the login.

## Alternatives considered

- Asking for a confirmation: refused, a prompt cannot be answered in a script and a login is already an act the person starts.
- Pinning the issuer in the CLI's own configuration: no such configuration exists and the CLI is meant to need none.
