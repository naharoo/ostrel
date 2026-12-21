import { create } from '@bufbuild/protobuf';
import { SpanKind, SpanStatusCode } from '@opentelemetry/api';
import { describe, expect, it } from 'vitest';

import type { Ostrel } from './ostrel.js';
import { bounded } from './testing/bounded.js';
import { CALL_ID, accepted } from './testing/frames.js';
import { cleanAfterEach } from './testing/gateway-rig.js';
import { contextOf, inContext, type RemoteTrace } from './testing/otel-context.js';
import { CALL_SPAN_ID, recordSpans } from './testing/recording-tracer.js';
import { acceptedStreaming, itemMessage } from './testing/stream-frames.js';
import {
  ANNOUNCE,
  CHAT,
  SYNC,
  WATCH,
  announceOp,
  chatOp,
  serving,
  streamWorld,
  syncOp,
  watchOp,
} from './testing/stream-world.js';
import {
  GetCallRequestSchema,
  TraceContextSchema,
} from './wire/gen/ostrel/gateway/v1/gateway_pb.js';

cleanAfterEach();

const spans = recordSpans();
const request = create(GetCallRequestSchema, { callId: CALL_ID });
const IN: RemoteTrace = {
  span: {
    traceId: '4bf92f3577b34da6a3ce929d0e0e4736',
    spanId: '00f067aa0ba902b7',
    sampled: true,
    traceState: 'vendor=a',
  },
  baggage: [['tier', 'gold']],
};
const CARRIED = {
  traceparent: `00-4bf92f3577b34da6a3ce929d0e0e4736-${CALL_SPAN_ID}-01`,
  tracestate: 'vendor=a',
  baggage: 'tier=gold',
};

interface Shape {
  readonly name: string;
  readonly op: string;
  /** Opens a call of the shape and answers once it was accepted or refused. */
  readonly open: (ostrel: Ostrel) => Promise<unknown>;
  readonly accept: Uint8Array;
}

const SHAPES: readonly Shape[] = [
  {
    name: 'a request stream',
    op: WATCH,
    open: (ostrel) => ostrel.requestStream(watchOp, itemMessage('r')).callId(),
    accept: acceptedStreaming(),
  },
  {
    name: 'a stream-request',
    op: SYNC,
    open: (ostrel) => ostrel.streamRequest(syncOp).callId(),
    accept: acceptedStreaming(),
  },
  {
    name: 'a channel',
    op: CHAT,
    open: (ostrel) => ostrel.channel(chatOp).callId(),
    accept: acceptedStreaming(),
  },
  {
    name: 'a broadcast',
    op: ANNOUNCE,
    open: (ostrel) => ostrel.branches(announceOp, request),
    accept: accepted(),
  },
];

describe.each(SHAPES)('the span of $name', (shape) => {
  it('is a client child of the span the caller is in, and the header carries its context and the baggage', async () => {
    const before = spans.length;
    const w = await streamWorld();
    const opening = inContext(contextOf(IN), () => shape.open(w.ostrel));
    const served = await serving(w.peer, shape.accept);
    await bounded('the open', opening);

    expect(served.header.trace).toEqual(create(TraceContextSchema, CARRIED));
    expect(spans.length - before).toBe(1);
    const span = spans[before];
    expect(span?.name).toBe(`ostrel.call ${shape.op}`);
    expect(span?.options?.kind).toBe(SpanKind.CLIENT);
    expect(span?.parent?.spanId).toBe('00f067aa0ba902b7');
    expect(span?.attributes).toEqual({ 'ostrel.call_id': CALL_ID });
    expect(span?.status).toBeUndefined();
    expect(span?.ended).toBe(1);
  });

  it('carries no trace in the header where the caller is in none', async () => {
    const w = await streamWorld();
    const opening = shape.open(w.ostrel);
    const served = await serving(w.peer, shape.accept);
    await bounded('the open', opening);

    expect(served.header.trace).toBeUndefined();
  });

  it('is marked as an error naming the code as Rust writes it, and ended once, where the call was refused', async () => {
    const before = spans.length;
    const w = await streamWorld();
    const opening = shape.open(w.ostrel).catch(() => undefined);
    const arrived = await bounded('the stream', w.peer.nextStream());
    arrived.trailersOnly(14, 'draining');
    await bounded('the open', opening);

    expect(spans.length - before).toBe(1);
    expect(spans[before]?.status).toEqual({
      code: SpanStatusCode.ERROR,
      message: 'the call failed with Unavailable',
    });
    expect(spans[before]?.ended).toBe(1);
  });
});
