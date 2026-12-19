import { fromBinary, isMessage, toBinary, type Message } from '@bufbuild/protobuf';

import type { Declared, Incoming, OpShape, OpSpec, Sender } from '../ops.js';
import { CancelledError } from './cancelled-error.js';
import type { Ctx } from './ctx.js';
import type { Handled, RawIncoming, RawSender, Serving, Start } from './serving.js';
import { IncomingError } from './stream-errors.js';

const NOT_THIS_KIND = 'a handler was started as another kind of op';

function undeclared(description: string): Handled {
  return { kind: 'undeclared', description };
}

/** What a thrown value says, with the causes it was thrown for. */
function describeFailure(error: unknown): string {
  if (!(error instanceof Error)) {
    return String(error);
  }
  return error.cause === undefined
    ? error.message
    : `${error.message}: ${describeFailure(error.cause)}`;
}

function isDeclared<E>(value: unknown): value is Declared<E> {
  return (
    typeof value === 'object' && value !== null && !('$typeName' in value) && 'declared' in value
  );
}

function nameOf(value: unknown): string {
  if (typeof value === 'object' && value !== null && '$typeName' in value) {
    return `an \`${String(value.$typeName)}\``;
  }
  return value === undefined ? 'undefined' : value === null ? 'null' : `a ${typeof value}`;
}

function declaredAnswer<Req extends Message, Res extends Message, E>(
  spec: OpSpec<Req, Res, E>,
  error: Declared<E>,
): Handled {
  let encoded;
  try {
    encoded = spec.errors.encode(error.declared);
  } catch (cause) {
    return undeclared(`the declared error does not encode: ${describeFailure(cause)}`);
  }
  return {
    kind: 'declared',
    typeName: encoded.typeName,
    payload: encoded.payload,
    retryable: error.retryable,
    message: error.message ?? '',
  };
}

/** How a handler that ran to its end was answered: what it returned, or what it threw. */
async function answered<Req extends Message, Res extends Message, E>(
  spec: OpSpec<Req, Res, E>,
  produce: () => Promise<unknown>,
  accepts: (value: unknown) => Handled,
): Promise<Handled> {
  let value: unknown;
  try {
    value = await produce();
  } catch (error) {
    return error instanceof CancelledError
      ? { kind: 'cancelled' }
      : undeclared(describeFailure(error));
  }
  if (isDeclared<E>(value)) {
    return declaredAnswer(spec, value);
  }
  return accepts(value);
}

function respondsWith<Req extends Message, Res extends Message, E>(
  spec: OpSpec<Req, Res, E>,
): (value: unknown) => Handled {
  return (value) =>
    isMessage(value, spec.response)
      ? { kind: 'response', payload: toBinary(spec.response, value) }
      : undeclared(
          `the handler answered ${nameOf(value)}, which is neither an \`${spec.response.typeName}\` nor a declared error`,
        );
}

function respondsWithNothing(value: unknown): Handled {
  return value === undefined
    ? { kind: 'response', payload: new Uint8Array() }
    : undeclared(
        `the handler answered ${nameOf(value)}, which is neither nothing nor a declared error`,
      );
}

function decoded<Req extends Message, Res extends Message, E>(
  spec: OpSpec<Req, Res, E>,
  payload: Uint8Array,
): Req | Handled {
  try {
    return fromBinary(spec.request, payload);
  } catch (error) {
    return undeclared(
      `the request does not decode as \`${spec.requestType}\`: ${describeFailure(error)}`,
    );
  }
}

function isHandled(value: Message | Handled): value is Handled {
  return !('$typeName' in value);
}

function incomingOf<Req extends Message, Res extends Message, E>(
  spec: OpSpec<Req, Res, E>,
  raw: RawIncoming,
): Incoming<Req> {
  return {
    async *[Symbol.asyncIterator]() {
      for await (const bytes of raw.items()) {
        try {
          yield fromBinary(spec.request, bytes);
        } catch (error) {
          throw IncomingError.undecodable(describeFailure(error));
        }
      }
    },
  };
}

function senderOf<Req extends Message, Res extends Message, E>(
  spec: OpSpec<Req, Res, E>,
  raw: RawSender,
): Sender<Res> {
  return {
    send(item) {
      return raw.send(toBinary(spec.response, item));
    },
  };
}

function serving<Req extends Message, Res extends Message, E>(
  spec: OpSpec<Req, Res, E>,
  shape: OpShape,
  run: (ctx: Ctx, start: Start) => Promise<Handled>,
): Serving {
  return { op: spec.id, shape, run };
}

export function unaryServing<Req extends Message, Res extends Message, E>(
  spec: OpSpec<Req, Res, E>,
  run: (ctx: Ctx, request: Req) => Promise<Res | Declared<E>>,
): Serving {
  return serving(spec, 'unary', async (ctx, start) => {
    if (start.kind !== 'unary') {
      return undeclared(NOT_THIS_KIND);
    }
    const request = decoded(spec, start.payload);
    return isHandled(request)
      ? request
      : answered(spec, () => run(ctx, request), respondsWith(spec));
  });
}

export function requestStreamServing<Req extends Message, Res extends Message, E>(
  spec: OpSpec<Req, Res, E>,
  // eslint-disable-next-line @typescript-eslint/no-invalid-void-type -- a stub's handler returns `void`, which `undefined` does not accept
  run: (ctx: Ctx, request: Req, out: Sender<Res>) => Promise<void | Declared<E>>,
): Serving {
  return serving(spec, 'requestStream', async (ctx, start) => {
    if (start.kind !== 'stream') {
      return undeclared(NOT_THIS_KIND);
    }
    const request = decoded(spec, start.request);
    return isHandled(request)
      ? request
      : answered(spec, () => run(ctx, request, senderOf(spec, start.sender)), respondsWithNothing);
  });
}

export function streamRequestServing<Req extends Message, Res extends Message, E>(
  spec: OpSpec<Req, Res, E>,
  run: (ctx: Ctx, items: Incoming<Req>) => Promise<Res | Declared<E>>,
): Serving {
  return serving(spec, 'streamRequest', (ctx, start) =>
    start.kind !== 'stream'
      ? Promise.resolve(undeclared(NOT_THIS_KIND))
      : answered(spec, () => run(ctx, incomingOf(spec, start.incoming)), respondsWith(spec)),
  );
}

export function channelServing<Req extends Message, Res extends Message, E>(
  spec: OpSpec<Req, Res, E>,
  // eslint-disable-next-line @typescript-eslint/no-invalid-void-type -- a stub's handler returns `void`, which `undefined` does not accept
  run: (ctx: Ctx, items: Incoming<Req>, out: Sender<Res>) => Promise<void | Declared<E>>,
): Serving {
  return serving(spec, 'channel', (ctx, start) =>
    start.kind !== 'stream'
      ? Promise.resolve(undeclared(NOT_THIS_KIND))
      : answered(
          spec,
          () => run(ctx, incomingOf(spec, start.incoming), senderOf(spec, start.sender)),
          respondsWithNothing,
        ),
  );
}
