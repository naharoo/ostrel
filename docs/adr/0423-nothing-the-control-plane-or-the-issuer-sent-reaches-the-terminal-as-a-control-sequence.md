# 0423. Nothing the control plane or the issuer sent reaches the terminal as a control sequence

- Status: Accepted
- Date: 2026-12-15

## Context

`ostrel ctl`, `ostrel ctl login` and `ostrel contract` print text that people other than the operator write: the
tenant and Client id of a call, the SDK a Responder names, the audit target, a problem's title and detail, the
body of a proxy's error page, the issuer's user code and refusals. Printed raw, an ESC, a U+009B (a one-character
CSI on terminals that honour 8-bit controls) or a line break moves the cursor, rewrites the screen or breaks a
table row.

## Decision

- One function, `terminal::safe`, writes out every C0 control, DEL, C1 control, line break, U+2028 and U+2029 as
  `\xNN` (below U+0100) or `\u{NNNN}`. Every table cell and column name, the detail view, a problem's title and
  detail, the verification URI, user code and every issuer text of a login, and the texts of the contract
  subcommands go through it.
- The body of an answer that is no JSON is cut to 512 characters, then escaped, and says where it was cut.
- `--output json` and a document layout write DEL, C1, U+2028 and U+2029 inside strings as `\uNNNN` (serde_json
  already escapes C0); an answer printed as JSON text in an error does the same.
- `--output yaml` keeps its emitter: `serde-saphyr` is in the workspace with its `deserialize` feature only, so
  it cannot write. A string with DEL, a C1 control, U+2028 or U+2029 is always double-quoted with `\uNNNN`
  escapes, and a test writes a set of hostile and ordinary values, parses them back with `serde-saphyr`
  (a dev-dependency of `ostrel`, already in the workspace) and compares them with the JSON they came from.

## Consequences

- A hostile value is shown as text and acts on nothing.
- A value that really holds a backslash is shown unchanged, so `\x1b` in a cell may be an escaped ESC or the
  literal text; `--output json` is the unambiguous form.
