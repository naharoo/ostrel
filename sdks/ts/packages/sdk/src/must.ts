/**
 * The error, once it is the kind the caller expects; any other is a bug of the sdk and is thrown on. No call site is
 * tested with an unexpected error injected: no real path delivers one, so a seam for it would test plumbing, and the
 * rule is pinned here once.
 */
export function must<T>(error: unknown, expected: (error: unknown) => error is T): T {
  if (expected(error)) {
    return error;
  }
  throw error;
}
