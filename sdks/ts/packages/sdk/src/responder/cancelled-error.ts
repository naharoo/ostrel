/** The error a handler throws to report that it stopped because its call was cancelled. */
export class CancelledError extends Error {
  override readonly name = 'CancelledError';
}
