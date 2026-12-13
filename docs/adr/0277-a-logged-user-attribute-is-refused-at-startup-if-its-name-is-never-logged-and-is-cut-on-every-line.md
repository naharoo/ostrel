# 0277. A logged user attribute is refused at startup if its name is never logged, and is cut on every line

- Status: Accepted
- Date: 2026-12-13

## Context

`observability.log_user_attributes` names attributes of a call's user that each line of the call carries as `user.<name>` ([§28.2](../spec/28-observability.md)). The log writer held every other value to the never-logged rule (a field whose name ends in `payload`, `token`, `secret`, … is written as `[redacted]`) but wrote these attributes in clear, whatever their name. An operator who named `access_token` got the token in every line of every call of that user. The values came from the user's token and were written at full length on every line, so the size of a line was the token's to choose, which [0275](0275-a-refused-user-token-is-logged-with-the-values-it-chose-escaped-and-cut-and-its-issuers-keys-are-refreshed-in-the-background.md) already bounded for a refused token's values.

## Decision

1. **A name the never-logged rule matches is refused at startup.** `observability.log_user_attributes[i]` whose name ends in one of the words of the rule is a structural violation (`NeverLogged`), reported by `config check` and by the start of a node, at the key of the entry. A config that asks for a secret in the log is a mistake the operator must be told of; dropping the name silently would leave them believing it is logged, and writing it redacted without a word would leave them with a line that looks like a working setting. The rule lives in `ostrel-config` (`is_never_logged`), the one place the config validation and the log writer can both reach, and `ostrel-core` re-exports it.
2. **The log writer holds the attribute to the rule as well.** An attribute whose name the rule matches is written as `[redacted]`, as any other field of a line is. The config refuses the name, so this is the guard that stays where a span comes from a source the config did not check.
3. **Each value is cut as 0275 cuts a value a token chose.** A text is cut to 64 characters, marked with `…` where something was left out; a list attribute is cut in the length of each entry the same way and to its first 16 entries, with a final `…` entry where entries were left out. A boolean and an integer are written as they are. A line therefore has a size the token does not choose, up to the number of names the operator listed.
4. `trace_user_attributes` is not checked: no node emits a span yet (`DEFERRED.md`, *User attributes in spans*), and the rule for spans is decided with them.

## Consequences

- A config that names `access_token` or `client_secret` in `log_user_attributes` no longer starts.
- The 64 characters and 16 entries are a limit of what an operator can read of an attribute in a log line; a longer value is meant to be read from the token, not from the log.
- The never-logged words are a list of suffixes: an attribute called `credential` (singular) or `jwt` is not matched. The list is the one the event fields already use, and widening it is one edit.
