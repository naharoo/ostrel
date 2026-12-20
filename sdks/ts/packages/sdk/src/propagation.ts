import {
  SpanKind,
  SpanStatusCode,
  context,
  isSpanContextValid,
  propagation,
  trace,
  type Context,
  type Span,
} from '@opentelemetry/api';
import { create } from '@bufbuild/protobuf';

import { compareUtf8 } from './order.js';
import { receivedBaggageText } from './responder/trace.js';
import { isBaggageKey } from './responder/trace-header.js';
import { TraceContextSchema, type TraceContext } from './wire/gen/ostrel/gateway/v1/gateway_pb.js';

const TRACER = 'ostrel-sdk';

/** The `ostrel.call` span of a call, a child of the span the application is in. */
export class CallSpan {
  readonly #context: Context;
  readonly #span: Span;

  private constructor(active: Context, span: Span) {
    this.#context = active;
    this.#span = span;
  }

  static begin(op: string): CallSpan {
    const parent = context.active();
    const span = trace
      .getTracer(TRACER)
      .startSpan(
        `ostrel.call ${op}`,
        { kind: SpanKind.CLIENT, attributes: { 'rpc.system': 'ostrel', 'ostrel.op': op } },
        parent,
      );
    return new CallSpan(trace.setSpan(parent, span), span);
  }

  /** The context the header of the call carries: this span's ids and the baggage of the application, or none where it has neither. */
  trace(): TraceContext | undefined {
    return traceOf(this.#context);
  }

  /** Names the call the node accepted. */
  accepted(callId: string): void {
    this.#span.setAttribute('ostrel.call_id', callId);
  }

  failed(description: string): void {
    this.#span.setStatus({ code: SpanStatusCode.ERROR, message: description });
  }

  /** Marks the call as failed with the code, named as Rust names it in the same words. */
  failedWith(code: string): void {
    this.failed(`the call failed with ${debugNameOf(code)}`);
  }

  end(): void {
    this.#span.end();
  }
}

/** The context of the span and baggage the application is in, or none where it has neither. */
export function currentTrace(): TraceContext | undefined {
  return traceOf(context.active());
}

function traceOf(active: Context): TraceContext | undefined {
  const span = trace.getSpanContext(active);
  const baggage = baggageOf(active);
  if (span === undefined || !isSpanContextValid(span)) {
    return baggage === ''
      ? undefined
      : create(TraceContextSchema, { traceparent: '', tracestate: '', baggage });
  }
  const flags = (span.traceFlags & 0xff).toString(16).padStart(2, '0');
  return create(TraceContextSchema, {
    traceparent: `00-${span.traceId}-${span.spanId}-${flags}`,
    tracestate: span.traceState?.serialize() ?? '',
    baggage,
  });
}

type Member = readonly [key: string, value: string, properties: string];

function compareMembers(left: Member, right: Member): number {
  return (
    compareUtf8(left[0], right[0]) ||
    compareUtf8(left[1], right[1]) ||
    compareUtf8(left[2], right[2])
  );
}

/**
 * The baggage a call carries: the text a handler received where its members are untouched, else the members whose key
 * is a token, sorted by key, value and properties by the bytes of their UTF-8, values percent-encoded.
 */
function baggageOf(active: Context): string {
  const received = receivedBaggageText(active);
  if (received !== undefined) {
    return received;
  }
  const entries = propagation.getBaggage(active)?.getAllEntries() ?? [];
  const members: Member[] = entries
    .filter(([key]) => isBaggageKey(key))
    .map(([key, entry]) => [key, entry.value, entry.metadata?.toString() ?? '']);
  return members
    .sort(compareMembers)
    .map(([key, value, properties]) =>
      properties === ''
        ? `${key}=${percentEncoded(value)}`
        : `${key}=${percentEncoded(value)};${properties}`,
    )
    .join(',');
}

const UNRESERVED = /[A-Za-z0-9\-._~]/;

function percentEncoded(text: string): string {
  let encoded = '';
  for (const byte of Buffer.from(text, 'utf8')) {
    const character = String.fromCharCode(byte);
    encoded +=
      byte < 0x80 && UNRESERVED.test(character)
        ? character
        : `%${byte.toString(16).toUpperCase().padStart(2, '0')}`;
  }
  return encoded;
}

/** What Rust's `Debug` prints for an outcome code, the variant of the generated enum: `NO_RESPONDERS` is `NoResponders`. */
function debugNameOf(code: string): string {
  return code
    .split('_')
    .map((word) => word.charAt(0) + word.slice(1).toLowerCase())
    .join('');
}
