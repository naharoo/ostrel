import { describe, expect, it } from 'vitest';

import { CallSpan, currentTrace } from './propagation.js';
import { contextOf } from './testing/otel-context.js';
import { context } from '@opentelemetry/api';

/** This file never installs a context manager: an application with OpenTelemetry's API and no SDK is in no trace, whatever it puts in a context. */
describe('an application that registered nothing with OpenTelemetry', () => {
  it('sends no trace, though the code runs inside a context that names a span and baggage', () => {
    const named = contextOf({
      span: {
        traceId: '4bf92f3577b34da6a3ce929d0e0e4736',
        spanId: '00f067aa0ba902b7',
        sampled: true,
      },
      baggage: [['tier', 'gold']],
    });
    expect(context.with(named, () => currentTrace())).toBeUndefined();
    expect(
      context.with(named, () => CallSpan.begin('acme.orders.v1.Orders/Create').trace()),
    ).toBeUndefined();
  });
});
