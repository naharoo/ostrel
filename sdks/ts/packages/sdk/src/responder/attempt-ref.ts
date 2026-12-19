/** An attempt of a call, or of one of its Broadcast branches: `branch` is empty for a call that has none. */
export interface AttemptRef {
  readonly callId: string;
  readonly branch: string;
  readonly attempt: number;
}

/** What identifies an attempt in a map. */
export function attemptKey(attempt: AttemptRef): string {
  return `${attempt.callId}|${attempt.branch}|${String(attempt.attempt)}`;
}

/** The order attempts are listed in, so a frame never depends on how they were taken. */
export function compareAttempts(left: AttemptRef, right: AttemptRef): number {
  return (
    compareText(left.callId, right.callId) ||
    compareText(left.branch, right.branch) ||
    left.attempt - right.attempt
  );
}

function compareText(left: string, right: string): number {
  return left === right ? 0 : left < right ? -1 : 1;
}
