import { AsyncLocalStorage } from 'node:async_hooks';

import type { TraceContext } from './ctx.js';

const TRACEPARENT = /^00-[0-9a-f]{32}-[0-9a-f]{16}-[0-9a-f]{2}$/;
const ZERO_TRACE = '0'.repeat(32);
const ZERO_SPAN = '0'.repeat(16);

const current = new AsyncLocalStorage<TraceContext | undefined>();

/** A traceparent of the one version the node writes: four fields, lower-case hex of the exact lengths, and neither id all zero. */
export function isTraceparent(text: string): boolean {
  if (!TRACEPARENT.test(text)) {
    return false;
  }
  const [, traceId, spanId] = text.split('-');
  return traceId !== ZERO_TRACE && spanId !== ZERO_SPAN;
}

/**
 * The context a handler of an invocation runs in: the span the node names, with its tracestate and the baggage as it
 * came. A traceparent that is no usable one is dropped and the baggage kept; where neither is left the handler
 * starts with no context.
 */
export function handlingContext(trace: TraceContext | undefined): TraceContext | undefined {
  if (trace === undefined) {
    return undefined;
  }
  const valid = isTraceparent(trace.traceparent);
  if (!valid && trace.baggage === '') {
    return undefined;
  }
  return {
    traceparent: valid ? trace.traceparent : '',
    tracestate: valid ? trace.tracestate : '',
    baggage: trace.baggage,
  };
}

/** Runs `run` in the trace `trace`, which a call made from it carries on, whatever it awaits. */
export function runInTrace<T>(trace: TraceContext | undefined, run: () => T): T {
  return current.run(trace, run);
}

/** The trace context of the handler this runs in, or of none. */
export function currentTrace(): TraceContext | undefined {
  return current.getStore();
}
