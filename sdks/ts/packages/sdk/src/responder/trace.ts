import {
  ROOT_CONTEXT,
  SpanKind,
  SpanStatusCode,
  baggageEntryMetadataFromString,
  context,
  createContextKey,
  isSpanContextValid,
  propagation,
  trace,
  type BaggageEntry,
  type Context,
  type Span,
} from '@opentelemetry/api';

import { compareUtf8 } from '../order.js';
import type { TraceContext } from './ctx.js';
import type { Log } from './log.js';
import {
  EMPTY_TRACE_STATE,
  decodeBaggage,
  parseTraceState,
  parseTraceparent,
  type BaggageMember,
} from './trace-header.js';

const TRACER = 'ostrel-sdk';
const RECEIVED = createContextKey('ostrel.received_baggage');

/** Members of one baggage are told apart by their key, which is unique in it, so the key alone orders them. */
function compareMembers(left: BaggageMember, right: BaggageMember): number {
  return compareUtf8(left[0], right[0]);
}

/** The members of the baggage of a context, in the order of their bytes. */
function membersOf(active: Context): BaggageMember[] {
  const entries = propagation.getBaggage(active)?.getAllEntries() ?? [];
  return entries
    .map(([key, entry]): BaggageMember => [key, entry.value, entry.metadata?.toString() ?? ''])
    .sort(compareMembers);
}

/** The baggage a handler received, kept with the text it came in. */
class Received {
  readonly header: string;
  readonly members: readonly BaggageMember[];

  constructor(header: string, members: readonly BaggageMember[]) {
    this.header = header;
    this.members = members;
  }

  matches(members: readonly BaggageMember[]): boolean {
    return JSON.stringify(members) === JSON.stringify(this.members);
  }
}

/**
 * The baggage header text a call made in `active` sends, if it is the one its handler received: the text as it came,
 * where the baggage still holds exactly the members that were decoded from it. Nothing where the baggage was changed,
 * or no handler received it, and the caller encodes the members.
 */
export function receivedBaggageText(active: Context): string | undefined {
  const received = active.getValue(RECEIVED);
  return received instanceof Received && received.matches(membersOf(active))
    ? received.header
    : undefined;
}

/** The trace and baggage a handler is in, as a scripted handler of the conformance suite reports them. */
export function traceReport(active: Context = context.active()): {
  trace_id: string | null;
  baggage: Record<string, string>;
} {
  const span = trace.getSpanContext(active);
  return {
    trace_id: span !== undefined && isSpanContextValid(span) ? span.traceId : null,
    baggage: Object.fromEntries(membersOf(active).map(([key, value]) => [key, value])),
  };
}

/** The span of a handler, and the context the handler runs in. */
export class Handling {
  readonly context: Context;
  readonly #span: Span;
  #ended = false;

  constructor(active: Context, span: Span) {
    this.context = active;
    this.#span = span;
  }

  /** Runs `run` with the context of the handler active, so that what it does before its first await is inside it. */
  run<T>(run: () => T): T {
    return context.with(this.context, run);
  }

  /** Ends the span, as an error that says why where the handler did not answer. */
  finish(failure: string | undefined): void {
    if (this.#ended) {
      return;
    }
    this.#ended = true;
    if (failure !== undefined) {
      this.#span.setStatus({ code: SpanStatusCode.ERROR, message: failure });
    }
    this.#span.end();
  }
}

function baggageOf(members: readonly BaggageMember[]) {
  const entries: Record<string, BaggageEntry> = {};
  for (const [key, value, properties] of members) {
    entries[key] =
      properties === ''
        ? { value }
        : { value, metadata: baggageEntryMetadataFromString(properties) };
  }
  return propagation.createBaggage(entries);
}

/**
 * The context a handler of `op`, serving `callId`, runs in: a consumer span that is a child of the span the trace
 * names, with the baggage it carries. A trace that names no usable span starts one, and never fails the handler.
 */
export function handling(
  op: string,
  callId: string,
  incoming: TraceContext | undefined,
  log: Log,
): Handling {
  let parent = ROOT_CONTEXT;
  if (incoming !== undefined) {
    const remote = parseTraceparent(incoming.traceparent);
    if (remote !== undefined) {
      parent = trace.setSpanContext(parent, {
        traceId: remote.traceId,
        spanId: remote.spanId,
        traceFlags: remote.flags,
        isRemote: true,
        traceState: parseTraceState(incoming.tracestate) ?? EMPTY_TRACE_STATE,
      });
    } else if (incoming.traceparent !== '') {
      log.write(
        'debug',
        `the traceparent of the invocation of ${callId} is not a valid one, so the handler starts a trace`,
      );
    }
    const members = decodeBaggage(incoming.baggage);
    if (members.length > 0) {
      parent = propagation.setBaggage(parent, baggageOf(members));
    }
    if (incoming.baggage !== '') {
      parent = parent.setValue(RECEIVED, new Received(incoming.baggage, membersOf(parent)));
    }
  }
  const span = trace.getTracer(TRACER).startSpan(
    `ostrel.handle ${op}`,
    {
      kind: SpanKind.CONSUMER,
      attributes: { 'rpc.system': 'ostrel', 'ostrel.op': op, 'ostrel.call_id': callId },
    },
    parent,
  );
  return new Handling(trace.setSpan(parent, span), span);
}
