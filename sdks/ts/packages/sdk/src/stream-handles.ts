import type { CallSnapshot } from './snapshot.js';
import type { Message } from '@bufbuild/protobuf';

import type { Result } from './result.js';
import type { StreamCall } from './streaming.js';
import type { BidiStream, ClientStream, ServerStream } from './streams.js';

/** The items of a call as an iteration, which stops reading the call where its consumer stops early. */
function iterating<Req extends Message, Res extends Message, E>(
  call: StreamCall<Req, Res, E>,
): AsyncIterator<Res, undefined> {
  return {
    async next() {
      const item = await call.next();
      if (item !== undefined) {
        return { done: false, value: item };
      }
      call.thrownIf(call.endOfItems());
      return { done: true, value: undefined };
    },
    return() {
      call.abandon();
      return Promise.resolve({ done: true, value: undefined });
    },
  };
}

async function itemsResult<Req extends Message, Res extends Message, E>(
  call: StreamCall<Req, Res, E>,
): Promise<Result<void, E>> {
  const result = await call.resultOfItems();
  call.thrownIf(result);
  return result;
}

async function responseResult<Req extends Message, Res extends Message, E>(
  call: StreamCall<Req, Res, E>,
): Promise<Result<Res, E>> {
  const result = await call.response();
  call.thrownIf(result);
  return result;
}

/** The items a responder sends for one request. */
export class ServerStreamOf<Req extends Message, Res extends Message, E> implements ServerStream<
  Res,
  E
> {
  readonly #call: StreamCall<Req, Res, E>;

  constructor(call: StreamCall<Req, Res, E>) {
    this.#call = call;
  }

  callId(): Promise<string | undefined> {
    return this.#call.callId();
  }

  cancel(reason?: string): Promise<CallSnapshot | undefined> {
    return this.#call.cancel(reason);
  }

  result(): Promise<Result<void, E>> {
    return itemsResult(this.#call);
  }

  [Symbol.asyncIterator](): AsyncIterator<Res, undefined> {
    return iterating(this.#call);
  }
}

/** The items a caller sends for one response. */
export class ClientStreamOf<Req extends Message, Res extends Message, E> implements ClientStream<
  Req,
  Res,
  E
> {
  readonly #call: StreamCall<Req, Res, E>;

  constructor(call: StreamCall<Req, Res, E>) {
    this.#call = call;
  }

  callId(): Promise<string | undefined> {
    return this.#call.callId();
  }

  send(item: Req): Promise<void> {
    return this.#call.send(item);
  }

  close(): Promise<void> {
    return this.#call.close();
  }

  abandonSender(): Promise<void> {
    return this.#call.abandonSender();
  }

  cancel(reason?: string): Promise<CallSnapshot | undefined> {
    return this.#call.cancel(reason);
  }

  result(): Promise<Result<Res, E>> {
    return responseResult(this.#call);
  }
}

/** Items in both directions. */
export class BidiStreamOf<Req extends Message, Res extends Message, E> implements BidiStream<
  Req,
  Res,
  E
> {
  readonly #call: StreamCall<Req, Res, E>;

  constructor(call: StreamCall<Req, Res, E>) {
    this.#call = call;
  }

  callId(): Promise<string | undefined> {
    return this.#call.callId();
  }

  send(item: Req): Promise<void> {
    return this.#call.send(item);
  }

  close(): Promise<void> {
    return this.#call.close();
  }

  abandonSender(): Promise<void> {
    return this.#call.abandonSender();
  }

  cancel(reason?: string): Promise<CallSnapshot | undefined> {
    return this.#call.cancel(reason);
  }

  result(): Promise<Result<void, E>> {
    return itemsResult(this.#call);
  }

  [Symbol.asyncIterator](): AsyncIterator<Res, undefined> {
    return iterating(this.#call);
  }
}
