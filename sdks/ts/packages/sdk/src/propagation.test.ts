import { create } from '@bufbuild/protobuf';
import { describe, expect, it } from 'vitest';

import { CallSpan, currentTrace } from './propagation.js';
import { TraceContextSchema } from './wire/gen/ostrel/gateway/v1/gateway_pb.js';
import { contextOf, inContext, type RemoteSpan } from './testing/otel-context.js';

const TRACE_ID = '4bf92f3577b34da6a3ce929d0e0e4736';
const SPAN_ID = '00f067aa0ba902b7';
const OP = 'acme.orders.v1.Orders/Create';
const SPAN: RemoteSpan = { traceId: TRACE_ID, spanId: SPAN_ID, sampled: true };

describe('the trace of a caller that is in none', () => {
  it('is none, for the context of the application and for the span of a call', () => {
    expect(currentTrace()).toBeUndefined();
    expect(CallSpan.begin(OP).trace()).toBeUndefined();
  });
});

describe('the trace of a caller that is inside a span', () => {
  it.each([
    [true, '01'],
    [false, '00'],
  ])(
    'is the traceparent of the span, its flags as two hex digits where sampled is %s',
    (sampled, flags) => {
      const trace = inContext(contextOf({ span: { ...SPAN, sampled } }), () => currentTrace());
      expect(trace).toEqual(
        create(TraceContextSchema, { traceparent: `00-${TRACE_ID}-${SPAN_ID}-${flags}` }),
      );
    },
  );

  it('carries the trace state as the span holds it', () => {
    const trace = inContext(contextOf({ span: { ...SPAN, traceState: 'vendor=a,other=b' } }), () =>
      currentTrace(),
    );
    expect(trace?.tracestate).toBe('vendor=a,other=b');
  });

  it('is the trace of the caller for the span of a call, which no tracer provider makes a span of its own', () => {
    const trace = inContext(contextOf({ span: { ...SPAN, traceState: 'vendor=a' } }), () =>
      CallSpan.begin(OP).trace(),
    );
    expect(trace).toEqual(
      create(TraceContextSchema, {
        traceparent: `00-${TRACE_ID}-${SPAN_ID}-01`,
        tracestate: 'vendor=a',
      }),
    );
  });
});

describe('the baggage of a caller', () => {
  it('is sent with no traceparent where the caller is in no span', () => {
    const trace = inContext(contextOf({ baggage: [['tier', 'gold']] }), () => currentTrace());
    expect(trace).toEqual(create(TraceContextSchema, { baggage: 'tier=gold' }));
  });

  it('is none where it holds no member and the caller is in no span', () => {
    expect(inContext(contextOf({ baggage: [] }), () => currentTrace())).toBeUndefined();
  });

  it('is its members, values percent-encoded by the bytes of their UTF-8, in the order of the bytes of their keys', () => {
    const trace = inContext(
      contextOf({
        span: SPAN,
        baggage: [
          ['b', 'x'],
          ['user', 'ana maria'],
          ['a', 'é/~-._'],
          ['B', ','],
          ['_k', ''],
        ],
      }),
      () => currentTrace(),
    );
    expect(trace?.baggage).toBe('B=%2C,_k=,a=%C3%A9%2F~-._,b=x,user=ana%20maria');
  });

  it('keeps the properties of a member after a semicolon', () => {
    const trace = inContext(
      contextOf({
        span: SPAN,
        baggage: [
          ['tier', 'gold', 'p=1'],
          ['alpha', 'x'],
        ],
      }),
      () => currentTrace(),
    );
    expect(trace?.baggage).toBe('alpha=x,tier=gold;p=1');
  });

  it('is sorted by the bytes of the UTF-8 of the keys, not by the units of their UTF-16', () => {
    const trace = inContext(
      contextOf({
        baggage: [
          ['\u{1F600}', '2'],
          ['\uFF5E', '1'],
        ],
      }),
      () => currentTrace(),
    );
    expect(trace?.baggage).toBe('\uFF5E=1,\u{1F600}=2');
  });
});
