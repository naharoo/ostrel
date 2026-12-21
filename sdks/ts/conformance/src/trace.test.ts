import { context, propagation, trace } from '@opentelemetry/api';
import { describe, expect, it } from 'vitest';

import { TraceArgumentError, inTrace } from './trace.js';

const PARENT = '00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01';

describe('the trace a command runs in', () => {
  it('is the remote span, its state and its baggage with the values decoded, for what the command does', () => {
    const seen = inTrace(
      { traceparent: PARENT, tracestate: 'vendor=a', baggage: 'user=ana%20maria,tier=gold;p=1' },
      () => ({
        span: trace.getSpanContext(context.active()),
        baggage: propagation
          .getBaggage(context.active())
          ?.getAllEntries()
          .map(([key, entry]) => [key, entry.value]),
      }),
    );
    expect(seen.span).toMatchObject({
      traceId: '4bf92f3577b34da6a3ce929d0e0e4736',
      spanId: '00f067aa0ba902b7',
      traceFlags: 1,
      isRemote: true,
    });
    expect(seen.span?.traceState?.serialize()).toBe('vendor=a');
    expect(seen.baggage).toEqual([
      ['user', 'ana maria'],
      ['tier', 'gold'],
    ]);
  });

  it('is none for the command that is given none, and is left once the command is done', () => {
    inTrace({ traceparent: PARENT }, () => undefined);
    expect(trace.getSpanContext(context.active())).toBeUndefined();
  });

  it.each([
    ['no object', 'x', 'the argument `trace` is no object'],
    ['an array', [], 'the argument `trace` is no object'],
    ['no traceparent', {}, 'the member `traceparent` of the argument `trace` is no text'],
    [
      'a tracestate that is no text',
      { traceparent: PARENT, tracestate: 1 },
      'the member `tracestate` of the argument `trace` is no text',
    ],
    [
      'a traceparent that is none',
      { traceparent: 'nope' },
      'the `traceparent` of the argument `trace` is not a traceparent',
    ],
  ])('is refused where the argument is %s', (_what, given, message) => {
    expect(() =>
      inTrace(given, () => {
        throw new Error('the command was not to run');
      }),
    ).toThrow(new TraceArgumentError(message));
  });
});
