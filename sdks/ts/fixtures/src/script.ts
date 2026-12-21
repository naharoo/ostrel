/** What the matrix sends and what it expects back, which is the same table in every language. */

export const ORDER_ID = 'matrix-1';
export const SKU = 'matrix-sku';
export const QUANTITY = 1;
export const WATCHED_ITEMS = 3;
export const SENT_ITEMS = 3;
export const CHATTED = ['a', 'b'] as const;
export const ANNOUNCED = 7;

export const EXCHANGES = [
  'request-response',
  'request-stream',
  'stream-request',
  'channel',
  'broadcast',
] as const;

export type Exchange = (typeof EXCHANGES)[number];

export const READY = 'ready';
export const NOT_READY_PREFIX = 'not ready: ';
export const FAILED_PREFIX = 'failed: ';
export const END = 'end';

/** How long the responder drains for when it is told to stop. */
export const DRAIN_TIMEOUT_MS = 3_000;

/** How many attempts a registration of the matrix takes at once. */
export const CAPACITY = 4;

/** The timeout of every call, past the matrix's own bound: a cell fails by its transcript, never by a bound of the fixture's own. */
export const CALL_TIMEOUT_MS = 600_000;
