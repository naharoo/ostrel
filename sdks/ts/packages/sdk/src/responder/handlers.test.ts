import { create } from '@bufbuild/protobuf';
import { describe, expect, it } from 'vitest';

import {
  channelHandler,
  channelOp,
  handlers,
  requestStreamHandler,
  requestStreamOp,
  streamRequestHandler,
  streamRequestOp,
  unaryHandler,
  unaryOp,
  type DeclaredErrors,
  type Handlers,
  type OpSpec,
} from '../ops.js';
import {
  CallStatusSchema,
  GetCallRequestSchema,
  type CallStatus,
  type GetCallRequest,
} from '../wire/gen/ostrel/gateway/v1/gateway_pb.js';
import { HandlersError, handlerSetOf } from './handlers.js';

const HASH = `sha256:${'a'.repeat(64)}`;
const OTHER_HASH = `sha256:${'b'.repeat(64)}`;
const DESCRIPTORS = Uint8Array.from([1, 2, 3]);

const NO_ERRORS: DeclaredErrors<never> = { decode: () => undefined, encode: (error) => error };

function specOf(id: string): OpSpec<GetCallRequest, CallStatus, never> {
  return {
    id,
    contentHash: HASH,
    requestType: 'ostrel.gateway.v1.GetCallRequest',
    request: GetCallRequestSchema,
    response: CallStatusSchema,
    errors: NO_ERRORS,
  };
}

const answer = (): Promise<CallStatus> => Promise.resolve(create(CallStatusSchema, {}));
const nothing = async (): Promise<void> => {
  // a handler that sends no item
};

function unary(id: string): ReturnType<typeof unaryHandler> {
  return unaryHandler(unaryOp(specOf(id)), answer);
}

function made(...ids: string[]): Handlers {
  return handlers(HASH, DESCRIPTORS, ids.map(unary));
}

describe('the handlers a responder serves', () => {
  it('are the handlers of the ops they name, with the contract they were generated from', () => {
    const set = handlerSetOf(made('acme.orders.v1.Orders/Create', 'acme.orders.v1.Orders/Cancel'));
    expect(set.contentHash).toBe(HASH);
    expect(set.descriptorSet).toBe(DESCRIPTORS);
    expect(set.ops()).toEqual(['acme.orders.v1.Orders/Cancel', 'acme.orders.v1.Orders/Create']);
    expect(set.handler('acme.orders.v1.Orders/Create')).toMatchObject({
      op: 'acme.orders.v1.Orders/Create',
      contract: 'acme.orders.v1',
      shape: 'unary',
    });
    expect(set.handler('acme.orders.v1.Orders/Missing')).toBeUndefined();
  });

  it('keep the shape of each op, a broadcast one served as the unary handler it is', () => {
    const set = handlerSetOf(
      handlers(HASH, DESCRIPTORS, [
        requestStreamHandler(requestStreamOp(specOf('acme.v1.Feed/Watch')), nothing),
        streamRequestHandler(streamRequestOp(specOf('acme.v1.Feed/Sync')), answer),
        channelHandler(channelOp(specOf('acme.v1.Feed/Chat')), nothing),
        unary('acme.v1.Feed/Count'),
      ]),
    );
    expect(set.ops().map((op) => [op, set.handler(op)?.shape])).toEqual([
      ['acme.v1.Feed/Chat', 'channel'],
      ['acme.v1.Feed/Count', 'unary'],
      ['acme.v1.Feed/Sync', 'streamRequest'],
      ['acme.v1.Feed/Watch', 'requestStream'],
    ]);
  });

  it('are refused when there is none', () => {
    expect(() => handlerSetOf(made())).toThrow(new HandlersError('no handler is given to serve'));
  });

  it('are refused when an op has two', () => {
    expect(() => handlerSetOf(made('acme.v1.Orders/Create', 'acme.v1.Orders/Create'))).toThrow(
      new HandlersError('the op `acme.v1.Orders/Create` has two handlers'),
    );
  });

  it('are refused when an op is named by no op id', () => {
    expect(() => handlerSetOf(made('Orders'))).toThrow(
      new HandlersError(
        '`Orders` is no op id: OpId must separate the service from the method with `/`',
      ),
    );
  });

  it.each([
    ['md5:00', 'content hash must start with `sha256:`'],
    [`sha256:${'a'.repeat(63)}`, 'content hash digest is 63 characters long, expected 64'],
    [
      `sha256:${'a'.repeat(5)}A${'a'.repeat(58)}`,
      "content hash digest may contain only lowercase hex digits, found 'A' at character 5",
    ],
  ])('are refused when the content hash is %j', (hash, why) => {
    expect(() =>
      handlerSetOf(handlers(hash, DESCRIPTORS, [unary('acme.v1.Orders/Create')])),
    ).toThrow(new HandlersError(`the content hash of the contract is unreadable: ${why}`));
  });

  it('of two services of one contract are served together', () => {
    const together = made('acme.v1.Orders/Create').and(made('acme.v1.Quotes/Price'));
    expect(handlerSetOf(together).ops()).toEqual(['acme.v1.Orders/Create', 'acme.v1.Quotes/Price']);
  });

  it('of two services are refused when both handle an op', () => {
    const together = made('acme.v1.Orders/Create').and(made('acme.v1.Orders/Create'));
    expect(() => handlerSetOf(together)).toThrow(
      new HandlersError('the op `acme.v1.Orders/Create` has two handlers'),
    );
  });

  it('of two contracts are refused as one set', () => {
    const other = handlers(OTHER_HASH, DESCRIPTORS, [unary('acme.v1.Quotes/Price')]);
    expect(() => handlerSetOf(made('acme.v1.Orders/Create').and(other))).toThrow(
      new HandlersError(`the handlers belong to two contracts, \`${HASH}\` and \`${OTHER_HASH}\``),
    );
  });
});

describe('the order of the ops of a set, which is the order of Rust and not that of the text', () => {
  it('is by package, then service, then method, where a package is a prefix of another', () => {
    const set = handlerSetOf(
      made('a.v1.sub.v1.Svc/M', 'a.v1.zed/M', 'a.v1.Svc/M', 'a.v1.zed.v1.Svc/M'),
    );
    expect(set.ops()).toEqual([
      'a.v1.Svc/M',
      'a.v1.zed/M',
      'a.v1.sub.v1.Svc/M',
      'a.v1.zed.v1.Svc/M',
    ]);
  });
});
