import { create } from '@bufbuild/protobuf';
import { describe, expect, it } from 'vitest';

import {
  bytesFromBase64,
  broadcastOp,
  channelHandler,
  channelOp,
  declared,
  handlers,
  requestStreamHandler,
  requestStreamOp,
  streamRequestHandler,
  streamRequestOp,
  unaryHandler,
  unaryOp,
  type DeclaredErrors,
  type OpSpec,
} from './ops.js';
import {
  CallStatusSchema,
  GetCallRequestSchema,
  type CallStatus,
  type GetCallRequest,
} from './wire/gen/ostrel/gateway/v1/gateway_pb.js';

const NO_ERRORS: DeclaredErrors<never> = {
  decode: () => undefined,
  encode: (error) => error,
};

const spec: OpSpec<GetCallRequest, CallStatus, never> = {
  id: 'acme.orders.v1.Orders/Create',
  contentHash: 'sha256:00',
  requestType: 'ostrel.gateway.v1.GetCallRequest',
  request: GetCallRequestSchema,
  response: CallStatusSchema,
  errors: NO_ERRORS,
};

describe('an op', () => {
  it.each([
    ['unary', unaryOp],
    ['broadcast', broadcastOp],
    ['requestStream', requestStreamOp],
    ['streamRequest', streamRequestOp],
    ['channel', channelOp],
  ] as const)('is its spec and the %s shape it was made as', (shape, make) => {
    const op = make(spec);
    expect(op.shape).toBe(shape);
    expect(op.spec).toBe(spec);
  });
});

describe('a declared error', () => {
  it('has no message and is not retryable unless it is made so', () => {
    expect(declared({ type: 'X' })).toEqual({
      declared: { type: 'X' },
      message: undefined,
      retryable: false,
    });
  });

  it('carries the message and the retryability it was given', () => {
    expect(declared({ type: 'X' }, { message: 'none left', retryable: true })).toEqual({
      declared: { type: 'X' },
      message: 'none left',
      retryable: true,
    });
  });
});

describe('the handlers of a contract', () => {
  it('are the entries of its ops with the content hash and the descriptor set they were generated from', () => {
    const run = (): Promise<CallStatus> => Promise.resolve(create(CallStatusSchema, {}));
    const entry = unaryHandler(unaryOp(spec), run);
    const descriptors = Uint8Array.from([1, 2]);
    const bundled = handlers('sha256:00', descriptors, [entry]);
    expect(bundled).toMatchObject({
      contentHash: 'sha256:00',
      descriptorSet: descriptors,
      entries: [entry],
    });
    expect(entry).toMatchObject({ op: { spec }, run });
  });
});

describe('the handlers of the streaming ops', () => {
  const run = async (): Promise<void> => {
    // a handler that sends its items and answers nothing
  };
  const reply = (): Promise<CallStatus> => Promise.resolve(create(CallStatusSchema, {}));

  it('are entries that hold their op and what runs', () => {
    const watching = requestStreamHandler(requestStreamOp(spec), run);
    const collecting = streamRequestHandler(streamRequestOp(spec), reply);
    const talking = channelHandler(channelOp(spec), run);
    expect(watching).toMatchObject({ op: { shape: 'requestStream' }, run });
    expect(collecting).toMatchObject({ op: { shape: 'streamRequest' }, run: reply });
    expect(talking).toMatchObject({ op: { shape: 'channel' }, run });
  });
});

describe('a descriptor set in base64', () => {
  it('is its bytes', () => {
    expect([...bytesFromBase64('AQID')]).toEqual([1, 2, 3]);
    expect([...bytesFromBase64('AQI=')]).toEqual([1, 2]);
    expect([...bytesFromBase64('')]).toEqual([]);
  });

  it.each(['A', 'AQI', 'A=QI', 'AQ!D', ' AQID'])('is refused when it is %j', (text) => {
    expect(() => bytesFromBase64(text)).toThrow(new RangeError('the descriptor set is no base64'));
  });
});
