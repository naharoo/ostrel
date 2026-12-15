# 0421. No token and no device code leaves the CLI in output, an error or a log

- Status: Accepted
- Date: 2026-12-15

## Context

The login handles an access token, a refresh token and a device code; an error that quotes an answer, or a `Debug` of a struct that holds one, would put it in a terminal, a CI log or a bug report.

## Decision

- **Each secret is a newtype with a redacting `Debug`**: `Token` (access), `RefreshToken`, `DeviceCode`. The text leaves a type through one method each, to the request that presents it and to the file that keeps it.
- **No error quotes an answer.** A missing member is named by its name (`the issuer's token answer has no `expires_in``), an answer that is not JSON by its URL and status, a refusal by the error code and description the issuer sent, a file that is not the format by its position. Answers are read as JSON values and picked apart by name, never through a deserialiser whose messages quote the value that did not fit.
- **The instructions of the login name the user code and the verification URI, which are for the person to read**, and never the device code.
- Tests plant each secret in the scripted answers and search everything a command printed, in each output and each outcome.

## Consequences

An error from the issuer is less detailed than its body; the code and the description the RFC defines are what a person needs.

## Alternatives considered

- Redacting by pattern after the fact: refused, because a secret in an unusual place escapes it.
