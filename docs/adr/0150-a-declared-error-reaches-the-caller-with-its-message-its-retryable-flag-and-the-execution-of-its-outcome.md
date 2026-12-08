# 0150. A declared error reaches the caller with its message, its retryable flag and the execution of its outcome

- Status: Accepted
- Date: 2026-12-07

## Context

`CallError::App` held the decoded union of the errors an op declares and nothing else, and `CallError::executed` answered `YES` for it whatever the call's outcome said. A handler that marks an error retryable or gives it a message ([0147](0147-a-handler-returns-a-handler-error-which-marks-a-declared-error-retryable-or-carries-its-message-or-reports-its-cancellation.md)) was therefore never heard by a caller of the generated client, and a retryable error that became final because its op's `retry_on` does not list `APP_ERROR_RETRYABLE` was reported as executed, where the outcome says `NO`.

## Decision

`CallError::App` holds a `Declared<E>`: the op's own error union beside what the wire carried, read through `error()` (or `into_error()`), `message()`, `is_retryable()` and `executed()`. `Completion::Declared`'s `DeclaredError` carries the `executed` of the call's outcome, and `CallError::executed` answers the value of the outcome for `App` as it does for a failure, never a constant. The generated client builds the value with `DeclaredError::declared(error)`; `Declared::new` builds one by hand. `Declared` displays as the error it holds. An error the generated client cannot pass on, because the op does not declare it or its payload does not decode, becomes an `Interruption` that carries the `executed` of the same outcome, so the failure the caller reads says what the outcome said.

## Consequences

- A caller matches `CallError::App(declared)` and then `declared.error()` for the union, where it matched the union itself.
- The sentence of the caller API that shows `CallError::App(CreateError::InsufficientStock(e))` is brought in line.
