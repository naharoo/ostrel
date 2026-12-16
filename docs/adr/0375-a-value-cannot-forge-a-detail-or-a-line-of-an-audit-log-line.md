# 0375. A value cannot forge a detail or a line of an audit log line

- Status: Accepted. Amends [0357](0357-one-audit-log-writes-the-record-of-the-spec-to-the-log-and-the-backend.md)
- Date: 2026-12-14
- Relation: Amends [0357](0357-one-audit-log-writes-the-record-of-the-spec-to-the-log-and-the-backend.md)

## Context

Details are joined as `name=value; name=value`, and the other values are written as plain text: a value holding `; name=x` forged a detail, and a newline forged a line in the text format.

## Decision

Every control character in a logged string value is written as its escape. Inside `details`, `\` and `;` are also escaped (`\\`, `\;`), so a value cannot end its detail and start another. The stored record keeps the raw values; only the log line is escaped.

## Consequences

A subject with a space can still look like a field in the text format, where fields are separated by spaces; the default format is JSON, which escapes values.
