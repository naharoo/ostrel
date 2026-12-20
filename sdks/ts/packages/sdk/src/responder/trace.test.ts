import {
  SpanKind,
  SpanStatusCode,
  baggageEntryMetadataFromString,
  context,
  propagation,
  trace,
  type Context,
} from '@opentelemetry/api';
import { describe, expect, it } from 'vitest';

import { contextOf, installContextManager } from '../testing/otel-context.js';
import { CALL_SPAN_ID, recordSpans } from '../testing/recording-tracer.js';
import { recordingLog } from '../testing/recording-log.js';
import { handling, receivedBaggageText, traceReport } from './trace.js';

installContextManager();
const spans = recordSpans();

const OP = 'acme.orders.v1.Orders/Create';
const CALL = 'c_01890a5d-ac96-774b-bcce-b302099a8057';
const TRACE = '0af7651916cd43dd8448eb211c80319c';
const SPAN = 'b7ad6b7169203331';
const PARENT = `00-${TRACE}-${SPAN}-01`;
const NO_TRACE = { traceparent: '', tracestate: '', baggage: '' };

function started(trace: Parameters<typeof handling>[2], log = recordingLog()) {
  const before = spans.length;
  const running = handling(OP, CALL, trace, log);
  const span = spans[before];
  if (span === undefined || spans.length !== before + 1) {
    throw new Error('a handling was to start exactly one span');
  }
  return { running, span, log };
}

function members(active: Context): [string, string, string][] {
  return (propagation.getBaggage(active)?.getAllEntries() ?? []).map(([key, entry]) => [
    key,
    entry.value,
    entry.metadata?.toString() ?? '',
  ]);
}

describe('the span of a handler', () => {
  it('is a consumer span named for the op, with the system, the op and the call', () => {
    const { span } = started(undefined);
    expect(span.name).toBe(`ostrel.handle ${OP}`);
    expect(span.options?.kind).toBe(SpanKind.CONSUMER);
    expect(span.options?.attributes).toEqual({
      'rpc.system': 'ostrel',
      'ostrel.op': OP,
      'ostrel.call_id': CALL,
    });
  });

  it('is a child of the remote span the invocation names, with its flags and its tracestate', () => {
    const { span } = started({ traceparent: PARENT, tracestate: 'a=1,b=2', baggage: '' });
    expect(span.parent).toMatchObject({
      traceId: TRACE,
      spanId: SPAN,
      traceFlags: 1,
      isRemote: true,
    });
    expect(span.parent?.traceState?.serialize()).toBe('a=1,b=2');
  });

  it('keeps the flags of a span that was not sampled', () => {
    const { span } = started({
      traceparent: `00-${TRACE}-${SPAN}-00`,
      tracestate: '',
      baggage: '',
    });
    expect(span.parent?.traceFlags).toBe(0);
  });

  it('is no error where the handler answered, and ended once', () => {
    const { running, span } = started(undefined);
    running.finish(undefined);
    expect(span.status).toBeUndefined();
    expect(span.ended).toBe(1);
  });

  it('is an error that says why where the handler failed, and ended once', () => {
    const { running, span } = started(undefined);
    running.finish('it failed');
    expect(span.status).toEqual({ code: SpanStatusCode.ERROR, message: 'it failed' });
    expect(span.ended).toBe(1);
  });

  it('is ended once, and keeps the first reason, where the handler is finished twice', () => {
    const { running, span } = started(undefined);
    running.finish('first');
    running.finish('second');
    expect(span.status).toEqual({ code: SpanStatusCode.ERROR, message: 'first' });
    expect(span.ended).toBe(1);
  });
});

describe('the context a handler runs in', () => {
  it('has the handler span active, and the baggage of the invocation, before the first await', () => {
    const { running } = started({
      traceparent: PARENT,
      tracestate: '',
      baggage: 'user=ana%2Fmaria;p=1,tier=gold',
    });
    const seen = running.run(() => ({
      span: trace.getSpanContext(context.active())?.spanId,
      members: members(context.active()),
    }));
    expect(seen.span).toBe(CALL_SPAN_ID);
    expect(seen.members).toEqual([
      ['user', 'ana/maria', 'p=1'],
      ['tier', 'gold', ''],
    ]);
  });

  it('is left again where the handler returns, and the span of the application is the one that is active', () => {
    const { running } = started(undefined);
    const outside = context.active();
    running.run(() => undefined);
    expect(context.active()).toBe(outside);
  });

  it('returns what the handler returned, and lets what it threw through', () => {
    const { running } = started(undefined);
    expect(running.run(() => 7)).toBe(7);
    expect(() =>
      running.run(() => {
        throw new RangeError('boom');
      }),
    ).toThrow(new RangeError('boom'));
  });
});

describe('an invocation that names no trace', () => {
  it('starts a span of a trace of its own, and says nothing', () => {
    const { span, log, running } = started(undefined);
    expect(span.parent).toBeUndefined();
    expect(members(running.context)).toEqual([]);
    expect(log.entries).toEqual([]);
  });

  it('is the same where the context is empty', () => {
    const { span, log } = started(NO_TRACE);
    expect(span.parent).toBeUndefined();
    expect(log.entries).toEqual([]);
  });

  it('keeps only the baggage where it names no span, and says nothing', () => {
    const { span, log, running } = started({ ...NO_TRACE, baggage: 'a=1' });
    expect(span.parent).toBeUndefined();
    expect(members(running.context)).toEqual([['a', '1', '']]);
    expect(log.entries).toEqual([]);
  });

  it('keeps only the span where it names no baggage', () => {
    const { span, running } = started({ ...NO_TRACE, traceparent: PARENT });
    expect(span.parent?.spanId).toBe(SPAN);
    expect(members(running.context)).toEqual([]);
  });
});

describe('a traceparent that is not one the node writes', () => {
  const REFUSED = [
    'nonsense',
    `01-${TRACE}-${SPAN}-01`,
    `00-${TRACE.toUpperCase()}-${SPAN}-01`,
    `00-${TRACE}-${SPAN}`,
    `00-${TRACE}-${SPAN}-01-extra`,
    `00-${TRACE.slice(1)}-${SPAN}-01`,
    `00-${TRACE}-${SPAN}-1`,
    `00-${'0'.repeat(32)}-${SPAN}-01`,
    `00-${TRACE}-${'0'.repeat(16)}-01`,
  ];

  it.each(REFUSED)(
    'starts a trace of its own where it is %j, and never fails the handler',
    (bad) => {
      const { span, running } = started({ traceparent: bad, tracestate: 'a=1', baggage: 'k=v' });
      expect(span.parent).toBeUndefined();
      expect(running.run(() => 1)).toBe(1);
      expect(members(running.context)).toEqual([['k', 'v', '']]);
    },
  );

  it.each(REFUSED)('is said at debug with the call, and never shown, where it is %j', (bad) => {
    const { log } = started({ traceparent: bad, tracestate: '', baggage: '' });
    expect(log.entries).toEqual([
      {
        level: 'debug',
        message: `the traceparent of the invocation of ${CALL} is not a valid one, so the handler starts a trace`,
      },
    ]);
    expect(JSON.stringify(log.entries)).not.toContain(bad);
  });
});

describe('a tracestate that does not parse', () => {
  it('is empty as a whole, and the traceparent is kept', () => {
    const { span, log } = started({ traceparent: PARENT, tracestate: 'a=1,b', baggage: '' });
    expect(span.parent?.spanId).toBe(SPAN);
    expect(span.parent?.traceState?.serialize()).toBe('');
    expect(log.entries).toEqual([]);
  });

  it('is empty where the traceparent is no usable one', () => {
    const { span } = started({ traceparent: 'x', tracestate: 'a=1', baggage: '' });
    expect(span.parent).toBeUndefined();
  });
});

describe('a baggage with a member that is not one', () => {
  it('drops that member only, and says nothing', () => {
    const { running, log } = started({
      ...NO_TRACE,
      baggage: 'a=1;x=y,not a member,b%20c=2,d=%zz,e=5,f=%ff,g=7',
    });
    expect(members(running.context)).toEqual([
      ['a', '1', 'x=y'],
      ['b%20c', '2', ''],
      ['e', '5', ''],
      ['g', '7', ''],
    ]);
    expect(log.entries).toEqual([]);
  });
});

describe('the baggage a handler received', () => {
  const HEADER = 'user=ana%2fmaria;prop=1;other,tier=gold ;p,odd member,k=%zz';

  function inside(baggage: string): Context {
    return started({ ...NO_TRACE, baggage }).running.context;
  }

  it('is sent on as the text it came in, where the handler did not change it', () => {
    expect(receivedBaggageText(inside(HEADER))).toBe(HEADER);
  });

  it('is sent on as the text it came in, where the handler set the very members it was given', () => {
    const same = propagation.setBaggage(
      inside('tier=gold ;p=1'),
      propagation.createBaggage({
        tier: { value: 'gold', metadata: baggageEntryMetadataFromString('p=1') },
      }),
    );
    expect(receivedBaggageText(same)).toBe('tier=gold ;p=1');
  });

  it('is encoded anew where the handler changed the properties of a member', () => {
    const other = propagation.setBaggage(
      inside('tier=gold;p=1'),
      propagation.createBaggage({
        tier: { value: 'gold', metadata: baggageEntryMetadataFromString('p=2') },
      }),
    );
    expect(receivedBaggageText(other)).toBeUndefined();
  });

  it('is encoded anew where the handler added a member', () => {
    const received = inside('a=1');
    const added = propagation.setBaggage(
      received,
      (propagation.getBaggage(received) ?? propagation.createBaggage()).setEntry('b', {
        value: '2',
      }),
    );
    expect(receivedBaggageText(added)).toBeUndefined();
  });

  it('is encoded anew where the handler changed the value of a member', () => {
    const received = inside('a=1');
    const changed = propagation.setBaggage(
      received,
      (propagation.getBaggage(received) ?? propagation.createBaggage()).setEntry('a', {
        value: '2',
      }),
    );
    expect(receivedBaggageText(changed)).toBeUndefined();
  });

  it('is encoded anew where the handler removed a member', () => {
    const received = inside('a=1,b=2');
    const removed = propagation.setBaggage(
      received,
      (propagation.getBaggage(received) ?? propagation.createBaggage()).removeEntry('b'),
    );
    expect(receivedBaggageText(removed)).toBeUndefined();
  });

  it('is sent on again where the handler changed it and changed it back', () => {
    const received = inside('a=1');
    const base = propagation.getBaggage(received) ?? propagation.createBaggage();
    const back = propagation.setBaggage(
      received,
      base.setEntry('a', { value: '2' }).setEntry('a', { value: '1' }),
    );
    expect(receivedBaggageText(back)).toBe('a=1');
  });

  it('is the text the node sent, byte for byte, with the members the runtime drops among its members', () => {
    const rust = 'user=ana%2fmaria;prop=1;other,tier=gold ;p';
    expect(receivedBaggageText(inside(rust))).toBe(rust);
    expect(receivedBaggageText(inside(`${rust},not a member,k=%zz, ,=x`))).toBe(
      `${rust},not a member,k=%zz, ,=x`,
    );
  });

  it('is none once a member was added to what was received, removed from it, or changed in its value or properties', () => {
    const received = inside('user=ana%2fmaria;prop=1,tier=gold');
    const base = propagation.getBaggage(received) ?? propagation.createBaggage();
    const where = (changed: typeof base) => propagation.setBaggage(received, changed);
    expect(receivedBaggageText(received)).toBe('user=ana%2fmaria;prop=1,tier=gold');
    expect(receivedBaggageText(where(base.setEntry('x', { value: '1' })))).toBeUndefined();
    expect(receivedBaggageText(where(base.removeEntry('tier')))).toBeUndefined();
    expect(receivedBaggageText(where(base.setEntry('tier', { value: 'silver' })))).toBeUndefined();
    expect(
      receivedBaggageText(
        where(
          base.setEntry('user', {
            value: 'ana/maria',
            metadata: baggageEntryMetadataFromString('prop=2'),
          }),
        ),
      ),
    ).toBeUndefined();
  });

  it('is none where the context holds no received baggage', () => {
    expect(receivedBaggageText(contextOf({ baggage: [['a', '1']] }))).toBeUndefined();
  });

  it('is sent on exactly as it came, whatever the order of its members, which is a text and not a set', () => {
    expect(receivedBaggageText(inside('b=2,a=1'))).toBe('b=2,a=1');
  });
});

describe('the report of a scripted handler on the trace it runs in', () => {
  function reported(trace: Parameters<typeof handling>[2]) {
    const { running } = started(trace);
    return running.run(() => traceReport());
  }

  it('names the trace id of a valid trace, and the decoded baggage', () => {
    expect(
      reported({ traceparent: PARENT, tracestate: '', baggage: 'user=ana%2Fmaria,tier=gold' }),
    ).toEqual({ trace_id: TRACE, baggage: { user: 'ana/maria', tier: 'gold' } });
  });

  it('names no trace id where the handler is in no valid trace, and no baggage where there is none', () => {
    expect(reported(undefined)).toEqual({ trace_id: null, baggage: {} });
  });

  it('keeps the baggage where there is no span', () => {
    expect(reported({ ...NO_TRACE, baggage: 'a=1,b=%zz,c=3' })).toEqual({
      trace_id: null,
      baggage: { a: '1', c: '3' },
    });
  });

  it('reports the context it is given, and the active one where it is given none', () => {
    expect(traceReport(contextOf({ baggage: [['k', 'v']] }))).toEqual({
      trace_id: null,
      baggage: { k: 'v' },
    });
    expect(traceReport()).toEqual({ trace_id: null, baggage: {} });
  });
});

describe('the order of the baggage a handler reports', () => {
  it('is by the bytes of the UTF-8 of the keys: U+FF04 (EF BC 84) before U+1F600 (F0 9F 98 80), whatever order they were set in', () => {
    const active = propagation.setBaggage(
      context.active(),
      propagation.createBaggage({
        '\u{1f600}': { value: 'grinning face' },
        b: { value: 'b' },
        '\u{ff04}': { value: 'fullwidth dollar sign' },
        a: { value: 'a' },
      }),
    );
    expect(Object.keys(traceReport(active).baggage)).toEqual(['a', 'b', '\u{ff04}', '\u{1f600}']);
  });
});
