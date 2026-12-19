import { create } from '@bufbuild/protobuf';
import { describe, expect, it } from 'vitest';

import { CallSpan, currentTrace } from './propagation.js';
import { TraceContextSchema } from './wire/gen/ostrel/gateway/v1/gateway_pb.js';
import { baggageEntryMetadataFromString, context, propagation } from '@opentelemetry/api';
import { handling } from './responder/trace.js';
import { recordingLog } from './testing/recording-log.js';
import {
  contextOf,
  inContext,
  installContextManager,
  type RemoteSpan,
} from './testing/otel-context.js';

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

describe('the baggage a handler received', () => {
  const RECEIVED = 'b=2, a=1;p=x,k=%c3%a9';
  const incoming = {
    traceparent: `00-${TRACE_ID}-${SPAN_ID}-01`,
    tracestate: '',
    baggage: RECEIVED,
  };

  function inHandler<T>(baggage: string, run: () => T): T {
    installContextManager();
    return handling(OP, 'c_1', { ...incoming, baggage }, recordingLog()).run(run);
  }

  it('goes out as the text it came in where the call a handler makes has not changed it, which is not the text the members are encoded to', () => {
    expect(inHandler(RECEIVED, () => currentTrace()?.baggage)).toBe(RECEIVED);
    expect(inHandler(RECEIVED, () => CallSpan.begin(OP).trace()?.baggage)).toBe(RECEIVED);
  });

  it('is encoded from its members where the handler added one, as the baggage of any caller', () => {
    const sent = inHandler(RECEIVED, () => {
      const changed = propagation.setBaggage(
        context.active(),
        (propagation.getBaggage(context.active()) ?? propagation.createBaggage()).setEntry('z', {
          value: 'last',
        }),
      );
      return context.with(changed, () => currentTrace()?.baggage);
    });
    expect(sent).toBe('a=1;p=x,b=2,k=%C3%A9,z=last');
  });

  it('keeps the properties of the members the handler did not touch where it changed one, and the new properties of the one it changed', () => {
    const sent = inHandler(RECEIVED, () => {
      const baggage = propagation.getBaggage(context.active()) ?? propagation.createBaggage();
      const changed = baggage.setEntry('b', {
        value: '3',
        metadata: baggageEntryMetadataFromString('q=y'),
      });
      const held = Object.fromEntries(
        changed.getAllEntries().map(([key, entry]) => [key, entry.metadata?.toString()]),
      );
      expect(held['a']).toBe('p=x');
      expect(held['b']).toBe('q=y');
      return context.with(
        propagation.setBaggage(context.active(), changed),
        () => currentTrace()?.baggage,
      );
    });
    expect(sent).toBe('a=1;p=x,b=3;q=y,k=%C3%A9');
  });
});

describe('the baggage of a caller that holds a member whose key is no token', () => {
  const REFUSED = ['bad key', 'bad=key', 'bad,key', 'bad;key', 'bad\tkey', '\u00e9', ''];
  const SENT = ['Upper', '-lead', '_lead', 'plus+', "!#$%&'*.^`|~"];
  const named = [...REFUSED, ...SENT, 'good'];

  it('is held whole by the API, so that what drops a key is this runtime and not the library under it', () => {
    const held = inContext(
      contextOf({ span: SPAN, baggage: named.map((key) => [key, '1'] as const) }),
      () => (propagation.getBaggage(context.active())?.getAllEntries() ?? []).map(([key]) => key),
    );
    expect([...held].sort()).toEqual([...named].sort());
  });

  it.each(REFUSED)('is sent without the member whose key is %j, as Rust sends none', (refused) => {
    const trace = inContext(
      contextOf({
        span: SPAN,
        baggage: [
          ['good', '1'],
          [refused, '2'],
        ],
      }),
      () => currentTrace(),
    );
    expect(trace?.baggage).toBe('good=1');
  });

  it('is sent with every member whose key is a token, upper-case and punctuation included', () => {
    const trace = inContext(
      contextOf({ span: SPAN, baggage: SENT.map((key) => [key, '1'] as const) }),
      () => currentTrace(),
    );
    expect(trace?.baggage.split(',').length).toBe(SENT.length);
    for (const key of SENT) {
      expect(trace?.baggage).toContain(`${key}=1`);
    }
  });

  it('is sent as no trace at all where every member is refused and the caller is in no span', () => {
    expect(
      inContext(contextOf({ baggage: [['bad key', '1']] }), () => currentTrace()),
    ).toBeUndefined();
  });
});
