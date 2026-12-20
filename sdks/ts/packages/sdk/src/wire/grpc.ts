import type { StreamClosure } from './connection.js';

const HEAD_BYTES = 5;

/** A message the sdk cannot read: compressed, over the limit, or with a flag no message has. */
export class GrpcError extends Error {
  override readonly name = 'GrpcError';
}

/** The message `payload` as one gRPC message of an uncompressed body. */
export function encodeMessage(payload: Uint8Array): Buffer {
  const message = Buffer.alloc(HEAD_BYTES + payload.length);
  message.writeUInt32BE(payload.length, 1);
  message.set(payload, HEAD_BYTES);
  return message;
}

/** Reads the messages of a response body as its chunks arrive. */
export class MessageReader {
  readonly #limit: number;
  #pending: Buffer = Buffer.alloc(0);

  constructor(limitBytes: number) {
    this.#limit = limitBytes;
  }

  /** The messages the chunk completes, in order. */
  push(chunk: Uint8Array): Uint8Array[] {
    this.#pending = Buffer.concat([this.#pending, chunk]);
    const messages: Uint8Array[] = [];
    while (this.#pending.length >= HEAD_BYTES) {
      const flag = this.#pending.readUInt8(0);
      if (flag === 1) {
        throw new GrpcError('a message is compressed, which the sdk neither asks for nor reads');
      }
      if (flag !== 0) {
        throw new GrpcError(
          `a message carries the flag ${String(flag)}, which is none a message has`,
        );
      }
      const length = this.#pending.readUInt32BE(1);
      if (length > this.#limit) {
        throw new GrpcError(
          `a message of ${String(length)} bytes is over the ${String(this.#limit)} bytes the client takes`,
        );
      }
      if (this.#pending.length < HEAD_BYTES + length) {
        break;
      }
      messages.push(this.#pending.subarray(HEAD_BYTES, HEAD_BYTES + length));
      this.#pending = this.#pending.subarray(HEAD_BYTES + length);
    }
    return messages;
  }

  /** Whether bytes of a message that has not come whole are held. */
  hasPartialMessage(): boolean {
    return this.#pending.length > 0;
  }
}

/** The status codes of gRPC, in the order of their numbers. */
export const RPC_CODES = [
  'OK',
  'CANCELLED',
  'UNKNOWN',
  'INVALID_ARGUMENT',
  'DEADLINE_EXCEEDED',
  'NOT_FOUND',
  'ALREADY_EXISTS',
  'PERMISSION_DENIED',
  'RESOURCE_EXHAUSTED',
  'FAILED_PRECONDITION',
  'ABORTED',
  'OUT_OF_RANGE',
  'UNIMPLEMENTED',
  'INTERNAL',
  'UNAVAILABLE',
  'DATA_LOSS',
  'UNAUTHENTICATED',
] as const;

export type RpcCode = (typeof RPC_CODES)[number];

/** Whether an rpc a gateway refused with this status is worth another attempt. */
export function isTransient(code: RpcCode): boolean {
  return TRANSIENT.has(code);
}

const TRANSIENT: ReadonlySet<RpcCode> = new Set([
  'CANCELLED',
  'UNKNOWN',
  'DEADLINE_EXCEEDED',
  'RESOURCE_EXHAUSTED',
  'ABORTED',
  'INTERNAL',
  'UNAVAILABLE',
]);

/** The status a wire value stands for; a value no status has is `UNKNOWN`. */
export function rpcCodeFromWire(value: number): RpcCode {
  return RPC_CODES[value] ?? 'UNKNOWN';
}

/** How an rpc ended when it carried no outcome of a call. */
export interface RpcStatus {
  readonly code: RpcCode;
  readonly message: string;
}

const FROM_HTTP: Readonly<Record<number, RpcCode>> = {
  400: 'INTERNAL',
  401: 'UNAUTHENTICATED',
  403: 'PERMISSION_DENIED',
  404: 'UNIMPLEMENTED',
  429: 'UNAVAILABLE',
  502: 'UNAVAILABLE',
  503: 'UNAVAILABLE',
  504: 'UNAVAILABLE',
};

const HTTP_OK = 200;

/** The status a closed stream ended with, or nothing when it ended without one. */
export function statusOf(closure: StreamClosure): RpcStatus | undefined {
  if (closure.grpcStatus !== undefined) {
    return { code: rpcCodeFromWire(closure.grpcStatus), message: closure.grpcMessage ?? '' };
  }
  if (closure.httpStatus !== undefined && closure.httpStatus !== HTTP_OK) {
    return {
      code: FROM_HTTP[closure.httpStatus] ?? 'UNKNOWN',
      message: `the node answered HTTP ${String(closure.httpStatus)}`,
    };
  }
  return undefined;
}
