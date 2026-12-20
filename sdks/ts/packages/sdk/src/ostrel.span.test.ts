import { create, toBinary } from '@bufbuild/protobuf';
import { SpanKind, SpanStatusCode } from '@opentelemetry/api';
import { describe, expect, it } from 'vitest';

import { unaryOp } from './ops.js';
import { Ostrel } from './ostrel.js';
import { bounded } from './testing/bounded.js';
import { CALL_ID, accepted, completed, decodeOf, ended } from './testing/frames.js';
import { cleanAfterEach, rig } from './testing/gateway-rig.js';
import { contextOf, inContext, type RemoteTrace } from './testing/otel-context.js';
import { CALL_SPAN_ID, recordSpans } from './testing/recording-tracer.js';
import {
  CallStatusSchema,
  GetCallRequestSchema,
  InvokeClientFrameSchema,
  OutcomeCode,
  TraceContextSchema,
} from './wire/gen/ostrel/gateway/v1/gateway_pb.js';

cleanAfterEach();

const spans = recordSpans();
const ID = 'acme.orders.v1.Orders/Create';
const op = unaryOp({
  id: ID,
  contentHash: 'sha256:abc',
  requestType: 'ostrel.gateway.v1.GetCallRequest',
  request: GetCallRequestSchema,
  response: CallStatusSchema,
  errors: { decode: () => undefined, encode: () => ({ typeName: '', payload: new Uint8Array() }) },
});
const request = create(GetCallRequestSchema, { callId: CALL_ID });
const answer = toBinary(CallStatusSchema, create(CallStatusSchema, { callId: CALL_ID, op: ID }));
const IN: RemoteTrace = {
  span: {
    traceId: '4bf92f3577b34da6a3ce929d0e0e4736',
    spanId: '00f067aa0ba902b7',
    sampled: true,
    traceState: 'vendor=a',
  },
  baggage: [['tier', 'gold']],
};

async function world() {
  const rigged = await rig();
  return { ...rigged, ostrel: new Ostrel(rigged.gateway) };
}

async function headerOf(arrived: { nextRequest: () => Promise<Uint8Array> }) {
  const frame = decodeOf(
    InvokeClientFrameSchema,
    await bounded('the header', arrived.nextRequest()),
  );
  if (frame.frame.case !== 'header') {
    throw new Error('the first message of a call was to be its header');
  }
  return frame.frame.value;
}

describe('the span of a call', () => {
  it('is started as a client child of the span the caller is in, with the op, and the header carries its context and the baggage of the caller', async () => {
    const before = spans.length;
    const w = await world();
    const calling = inContext(contextOf(IN), () => w.ostrel.call(op, request));
    const arrived = await bounded('the stream', w.peer.nextStream());
    arrived.open();
    expect((await headerOf(arrived)).trace).toEqual(
      create(TraceContextSchema, {
        traceparent: `00-4bf92f3577b34da6a3ce929d0e0e4736-${CALL_SPAN_ID}-01`,
        tracestate: 'vendor=a',
        baggage: 'tier=gold',
      }),
    );
    arrived.write(accepted());
    arrived.write(completed(answer));
    await bounded('the call', calling);
    expect(spans.length - before).toBe(1);
    const [span] = spans.slice(before);
    expect(span?.name).toBe(`ostrel.call ${ID}`);
    expect(span?.options?.kind).toBe(SpanKind.CLIENT);
    expect(span?.options?.attributes).toEqual({ 'rpc.system': 'ostrel', 'ostrel.op': ID });
    expect(span?.parent?.spanId).toBe('00f067aa0ba902b7');
    expect(span?.attributes).toEqual({ 'ostrel.call_id': CALL_ID });
    expect(span?.status).toBeUndefined();
    expect(span?.ended).toBe(1);
  });

  it.each([
    [OutcomeCode.THROTTLED, 'Throttled'],
    [OutcomeCode.NO_RESPONDERS, 'NoResponders'],
    [OutcomeCode.RESPONDER_FAILED, 'ResponderFailed'],
    [OutcomeCode.DEADLINE_EXCEEDED, 'DeadlineExceeded'],
  ])(
    'is marked as an error naming the code as Rust writes it, %s as %s, and ended once',
    async (code, name) => {
      const before = spans.length;
      const w = await world();
      const calling = w.ostrel.call(op, request);
      const arrived = await bounded('the stream', w.peer.nextStream());
      arrived.open();
      arrived.write(accepted());
      arrived.write(ended(code));
      await bounded('the call', calling);
      const span = spans[before];
      expect(span?.status).toEqual({
        code: SpanStatusCode.ERROR,
        message: `the call failed with ${name}`,
      });
      expect(span?.ended).toBe(1);
    },
  );

  it('is ended once the call was accepted where the call is only started, before its result is read', async () => {
    const before = spans.length;
    const w = await world();
    const starting = w.ostrel.start(op, request);
    const arrived = await bounded('the stream', w.peer.nextStream());
    arrived.open();
    arrived.write(accepted());
    await bounded('the start', starting);
    expect(spans[before]?.ended).toBe(1);
    expect(spans[before]?.attributes).toEqual({ 'ostrel.call_id': CALL_ID });
  });

  it('is marked as an error and ended where the call was refused before it was accepted', async () => {
    const before = spans.length;
    const w = await world();
    const calling = w.ostrel.call(op, request);
    const arrived = await bounded('the stream', w.peer.nextStream());
    arrived.open();
    arrived.write(ended(OutcomeCode.REJECTED));
    await bounded('the call', calling);
    expect(spans[before]?.status?.code).toBe(SpanStatusCode.ERROR);
    expect(spans[before]?.ended).toBe(1);
  });
});
