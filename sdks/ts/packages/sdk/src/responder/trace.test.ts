import { describe, expect, it } from 'vitest';

import { currentTrace, handlingContext, isTraceparent, runInTrace } from './trace.js';

const PARENT = '00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01';

describe('a traceparent the node writes', () => {
  it('is version 00, then a trace id, a span id and flags, in lower-case hex of the exact lengths', () => {
    expect(isTraceparent(PARENT)).toBe(true);
  });

  it.each([
    '',
    'nonsense',
    '01-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01',
    '00-0AF7651916CD43DD8448EB211C80319C-b7ad6b7169203331-01',
    '00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331',
    '00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01-extra',
    '00-0af7651916cd43dd8448eb211c80319-b7ad6b7169203331-01',
    `00-${'0'.repeat(32)}-b7ad6b7169203331-01`,
    '00-0af7651916cd43dd8448eb211c80319c-0000000000000000-01',
  ])('is none where it is %j', (text) => {
    expect(isTraceparent(text)).toBe(false);
  });
});

describe('the trace context a handler runs in', () => {
  it('is the span the node names with its tracestate and the baggage as it came', () => {
    const trace = { traceparent: PARENT, tracestate: 'a=b', baggage: 'k=v;p, odd member' };
    expect(handlingContext(trace)).toEqual(trace);
  });

  it('is none where the node named none', () => {
    expect(handlingContext(undefined)).toBeUndefined();
    expect(handlingContext({ traceparent: '', tracestate: '', baggage: '' })).toBeUndefined();
  });

  it('drops a traceparent that is no usable one and keeps the baggage, or is none where there is none', () => {
    expect(handlingContext({ traceparent: 'x', tracestate: 'a=b', baggage: 'k=v' })).toEqual({
      traceparent: '',
      tracestate: '',
      baggage: 'k=v',
    });
    expect(handlingContext({ traceparent: 'x', tracestate: 'a=b', baggage: '' })).toBeUndefined();
  });

  it('is what a call made from the handler finds, across its awaits, and nothing outside it', async () => {
    const trace = { traceparent: PARENT, tracestate: '', baggage: '' };
    expect(currentTrace()).toBeUndefined();
    const found = await runInTrace(trace, async () => {
      await Promise.resolve();
      return currentTrace();
    });
    expect(found).toEqual(trace);
    expect(currentTrace()).toBeUndefined();
  });

  it('is kept apart between two handlers that run at once', async () => {
    const one = { traceparent: PARENT, tracestate: '', baggage: '' };
    const two = { traceparent: '', tracestate: '', baggage: 'k=v' };
    const seen = await Promise.all([
      runInTrace(one, async () => {
        await Promise.resolve();
        return currentTrace();
      }),
      runInTrace(two, async () => {
        await Promise.resolve();
        return currentTrace();
      }),
    ]);
    expect(seen).toEqual([one, two]);
  });
});
