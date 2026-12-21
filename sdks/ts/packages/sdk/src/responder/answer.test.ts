import { create, toBinary } from '@bufbuild/protobuf';
import { describe, expect, it } from 'vitest';

import { declared, type DeclaredErrors, type OpSpec } from '../ops.js';
import { madeCtx } from '../testing/ctx.js';
import {
  CallStatusSchema,
  GetCallRequestSchema,
  type CallStatus,
  type GetCallRequest,
} from '../wire/gen/ostrel/gateway/v1/gateway_pb.js';
import {
  channelServing,
  requestStreamServing,
  streamRequestServing,
  unaryServing,
} from './answer.js';
import { CancelledError } from './cancelled-error.js';
import type { RawIncoming, RawSender, Serving } from './serving.js';
import { IncomingError, SendError } from './stream-errors.js';

interface Gone {
  readonly kind: 'gone';
  readonly id: string;
}

const ERRORS: DeclaredErrors<Gone> = {
  decode: () => undefined,
  encode: (error) => ({ typeName: 'acme.v1.Gone', payload: new TextEncoder().encode(error.id) }),
};

const spec: OpSpec<GetCallRequest, CallStatus, Gone> = {
  id: 'acme.v1.Orders/Create',
  contentHash: 'sha256:00',
  requestType: 'ostrel.gateway.v1.GetCallRequest',
  request: GetCallRequestSchema,
  response: CallStatusSchema,
  errors: ERRORS,
};

const request = (id: string): Uint8Array =>
  toBinary(GetCallRequestSchema, create(GetCallRequestSchema, { callId: id }));
const status = (id: string): CallStatus => create(CallStatusSchema, { callId: id });
const bytesOf = (text: string): Uint8Array => new TextEncoder().encode(text);

async function runUnary(serving: Serving, payload: Uint8Array): ReturnType<Serving['run']> {
  return serving.run(madeCtx().ctx, { kind: 'unary', payload });
}

function incomingOf(...items: (Uint8Array | Error)[]): RawIncoming {
  return {
    async *items() {
      for (const item of items) {
        if (item instanceof Error) {
          throw item;
        }
        yield await Promise.resolve(item);
      }
    },
  };
}

function senderTo(sent: Uint8Array[]): RawSender {
  return {
    send(payload) {
      sent.push(payload);
      return Promise.resolve();
    },
  };
}

describe('the answer of a unary handler', () => {
  const serving = unaryServing(spec, (_ctx, got) => Promise.resolve(status(got.callId)));

  it('is its op and shape, which the runtime routes an invocation by', () => {
    expect(serving.op).toBe('acme.v1.Orders/Create');
    expect(serving.shape).toBe('unary');
  });

  it('is the response it returned, encoded', async () => {
    expect(await runUnary(serving, request('c_1'))).toEqual({
      kind: 'response',
      payload: toBinary(CallStatusSchema, status('c_1')),
    });
  });

  it('is a declared error the op declares, encoded as the op says, with what it vouched and said', async () => {
    const failing = unaryServing(spec, () =>
      Promise.resolve(
        declared<Gone>({ kind: 'gone', id: 'x' }, { message: 'none left', retryable: true }),
      ),
    );
    expect(await runUnary(failing, request('c_1'))).toEqual({
      kind: 'declared',
      typeName: 'acme.v1.Gone',
      payload: bytesOf('x'),
      retryable: true,
      message: 'none left',
    });
    const plain = unaryServing(spec, () =>
      Promise.resolve(declared<Gone>({ kind: 'gone', id: 'y' })),
    );
    expect(await runUnary(plain, request('c_1'))).toEqual({
      kind: 'declared',
      typeName: 'acme.v1.Gone',
      payload: bytesOf('y'),
      retryable: false,
      message: '',
    });
  });

  it('is a failure the op does not declare when the declared error does not encode', async () => {
    const broken: OpSpec<GetCallRequest, CallStatus, Gone> = {
      ...spec,
      errors: {
        decode: () => undefined,
        encode: () => {
          throw new Error('no codec');
        },
      },
    };
    const failing = unaryServing(broken, () =>
      Promise.resolve(declared<Gone>({ kind: 'gone', id: 'x' })),
    );
    expect(await runUnary(failing, request('c_1'))).toEqual({
      kind: 'undeclared',
      description: 'the declared error does not encode: no codec',
    });
  });

  it('is a failure the op does not declare when the request does not decode', async () => {
    const result = await runUnary(serving, Uint8Array.from([0xff, 0xff]));
    expect(result).toEqual({
      kind: 'undeclared',
      description: expect.stringMatching(
        /^the request does not decode as `ostrel\.gateway\.v1\.GetCallRequest`: .+/u,
      ) as string,
    });
  });

  it('is a failure the op does not declare when the handler throws, with the causes in the description', async () => {
    const failing = unaryServing(spec, () =>
      Promise.reject(new Error('db refused', { cause: new Error('connection reset') })),
    );
    expect(await runUnary(failing, request('c_1'))).toEqual({
      kind: 'undeclared',
      description: 'db refused: connection reset',
    });
  });

  it('is a failure the op does not declare when the handler throws what is no error', async () => {
    const failing = unaryServing(spec, () => Promise.reject(new Error('', { cause: 'text' })));
    expect(await runUnary(failing, request('c_1'))).toEqual({
      kind: 'undeclared',
      description: ': text',
    });
    // eslint-disable-next-line @typescript-eslint/prefer-promise-reject-errors -- plain JavaScript may throw anything
    const odd = unaryServing(spec, () => Promise.reject('plain'));
    expect(await runUnary(odd, request('c_1'))).toEqual({
      kind: 'undeclared',
      description: 'plain',
    });
  });

  it.each([
    ['null', null, 'null'],
    ['a text', 'text', 'a string'],
    ['a number', 7, 'a number'],
  ])(
    'is a failure the op does not declare when the handler answers %s',
    async (_name, answer, named) => {
      // @ts-expect-error plain JavaScript may answer what is no response
      const wrong = unaryServing(spec, () => Promise.resolve(answer));
      expect(await runUnary(wrong, request('c_1'))).toEqual({
        kind: 'undeclared',
        description: `the handler answered ${named}, which is neither an \`ostrel.gateway.v1.CallStatus\` nor a declared error`,
      });
    },
  );

  it('is a failure the op does not declare when the handler answers what is no response of the op', async () => {
    // @ts-expect-error plain JavaScript may answer what is no response
    const wrong = unaryServing(spec, () => Promise.resolve(undefined));
    expect(await runUnary(wrong, request('c_1'))).toEqual({
      kind: 'undeclared',
      description:
        'the handler answered undefined, which is neither an `ostrel.gateway.v1.CallStatus` nor a declared error',
    });
    // @ts-expect-error plain JavaScript may answer a message of another type
    const other = unaryServing(spec, () => Promise.resolve(create(GetCallRequestSchema)));
    expect(await runUnary(other, request('c_1'))).toEqual({
      kind: 'undeclared',
      description:
        'the handler answered an `ostrel.gateway.v1.GetCallRequest`, which is neither an `ostrel.gateway.v1.CallStatus` nor a declared error',
    });
  });

  it('is the cancellation the handler reports with the error its context makes', async () => {
    const stopping = unaryServing(spec, () => Promise.reject(new CancelledError('stopped')));
    expect(await runUnary(stopping, request('c_1'))).toEqual({ kind: 'cancelled' });
  });

  it('is refused for an invocation that is no unary one', async () => {
    const result = await serving.run(madeCtx().ctx, {
      kind: 'stream',
      request: new Uint8Array(),
      incoming: incomingOf(),
      sender: senderTo([]),
    });
    expect(result).toEqual({
      kind: 'undeclared',
      description: 'a handler was started as another kind of op',
    });
  });
});

describe('the answer of a request-stream handler', () => {
  it('sends the items it writes and answers an empty response once it returns', async () => {
    const sent: Uint8Array[] = [];
    const serving = requestStreamServing(spec, async (_ctx, got, out) => {
      await out.send(status(got.callId));
      await out.send(status('second'));
    });
    expect(serving.op).toBe('acme.v1.Orders/Create');
    expect(serving.shape).toBe('requestStream');
    const result = await serving.run(madeCtx().ctx, {
      kind: 'stream',
      request: request('c_9'),
      incoming: incomingOf(),
      sender: senderTo(sent),
    });
    expect(result).toEqual({ kind: 'response', payload: new Uint8Array() });
    expect(sent).toEqual([
      toBinary(CallStatusSchema, status('c_9')),
      toBinary(CallStatusSchema, status('second')),
    ]);
  });

  it('answers a declared error the handler returns, and a failure of one it throws', async () => {
    const returning = requestStreamServing(spec, () =>
      Promise.resolve(declared<Gone>({ kind: 'gone', id: 'z' })),
    );
    const start = {
      kind: 'stream',
      request: request('c_9'),
      incoming: incomingOf(),
      sender: senderTo([]),
    } as const;
    expect(await returning.run(madeCtx().ctx, start)).toEqual({
      kind: 'declared',
      typeName: 'acme.v1.Gone',
      payload: bytesOf('z'),
      retryable: false,
      message: '',
    });
    const throwing = requestStreamServing(spec, () =>
      Promise.reject(SendError.stopped({ kind: 'gone' })),
    );
    expect(await throwing.run(madeCtx().ctx, start)).toEqual({
      kind: 'undeclared',
      description: 'the attempt has ended on the node',
    });
  });

  it('answers a failure the op does not declare when it returns anything but nothing or a declared error', async () => {
    // @ts-expect-error plain JavaScript may answer a response where the op has none
    const wrong = requestStreamServing(spec, () => Promise.resolve(status('x')));
    expect(
      await wrong.run(madeCtx().ctx, {
        kind: 'stream',
        request: request('c_9'),
        incoming: incomingOf(),
        sender: senderTo([]),
      }),
    ).toEqual({
      kind: 'undeclared',
      description:
        'the handler answered an `ostrel.gateway.v1.CallStatus`, which is neither nothing nor a declared error',
    });
  });

  it('answers a failure the op does not declare when the request does not decode, and refuses a unary start', async () => {
    const serving = requestStreamServing(spec, () => Promise.resolve(undefined));
    expect(
      await serving.run(madeCtx().ctx, {
        kind: 'stream',
        request: Uint8Array.from([0xff, 0xff]),
        incoming: incomingOf(),
        sender: senderTo([]),
      }),
    ).toEqual({
      kind: 'undeclared',
      description: expect.stringMatching(/^the request does not decode as `[^`]+`: .+/u) as string,
    });
    expect(await serving.run(madeCtx().ctx, { kind: 'unary', payload: new Uint8Array() })).toEqual({
      kind: 'undeclared',
      description: 'a handler was started as another kind of op',
    });
  });
});

describe('the answer of a stream-request handler', () => {
  const sum = streamRequestServing(spec, async (_ctx, items) => {
    const ids: string[] = [];
    for await (const item of items) {
      ids.push(item.callId);
    }
    return status(ids.join(','));
  });

  it('reads the items of the caller decoded, and answers the response it returns', async () => {
    expect(sum.shape).toBe('streamRequest');
    const result = await sum.run(madeCtx().ctx, {
      kind: 'stream',
      request: new Uint8Array(),
      incoming: incomingOf(request('a'), request('b')),
      sender: senderTo([]),
    });
    expect(result).toEqual({
      kind: 'response',
      payload: toBinary(CallStatusSchema, status('a,b')),
    });
  });

  it('throws where an item does not decode, which fails the handler as an error the op does not declare', async () => {
    const result = await sum.run(madeCtx().ctx, {
      kind: 'stream',
      request: new Uint8Array(),
      incoming: incomingOf(Uint8Array.from([0xff, 0xff])),
      sender: senderTo([]),
    });
    expect(result).toEqual({
      kind: 'undeclared',
      description: expect.stringMatching(/^an item of the caller does not decode: .+/u) as string,
    });
  });

  it('throws what ends the items of the caller', async () => {
    const result = await sum.run(madeCtx().ctx, {
      kind: 'stream',
      request: new Uint8Array(),
      incoming: incomingOf(request('a'), IncomingError.itemAfterHalfClose()),
      sender: senderTo([]),
    });
    expect(result).toEqual({
      kind: 'undeclared',
      description: 'the caller sent an item after it half-closed',
    });
  });
});

describe('the answer of a channel handler', () => {
  it('echoes the items it reads and answers an empty response once the caller half-closed', async () => {
    const sent: Uint8Array[] = [];
    const serving = channelServing(spec, async (_ctx, items, out) => {
      for await (const item of items) {
        await out.send(status(item.callId));
      }
    });
    expect(serving.shape).toBe('channel');
    const result = await serving.run(madeCtx().ctx, {
      kind: 'stream',
      request: new Uint8Array(),
      incoming: incomingOf(request('a')),
      sender: senderTo(sent),
    });
    expect(result).toEqual({ kind: 'response', payload: new Uint8Array() });
    expect(sent).toEqual([toBinary(CallStatusSchema, status('a'))]);
  });

  it('reports the cancellation the handler reports', async () => {
    const serving = channelServing(spec, () => Promise.reject(new CancelledError('stopped')));
    expect(
      await serving.run(madeCtx().ctx, {
        kind: 'stream',
        request: new Uint8Array(),
        incoming: incomingOf(),
        sender: senderTo([]),
      }),
    ).toEqual({ kind: 'cancelled' });
  });
});

describe('a handler started as another kind of op', () => {
  const unary = { kind: 'unary', payload: new Uint8Array() } as const;

  it.each([
    ['a stream-request', streamRequestServing(spec, () => Promise.resolve(status('x')))],
    ['a channel', channelServing(spec, () => Promise.resolve(undefined))],
  ])('is refused as the answer of %s handler, which needs a stream', async (_name, serving) => {
    expect(await serving.run(madeCtx().ctx, unary)).toEqual({
      kind: 'undeclared',
      description: 'a handler was started as another kind of op',
    });
  });
});
