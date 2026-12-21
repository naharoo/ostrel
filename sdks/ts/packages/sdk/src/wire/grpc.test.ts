import { describe, expect, it } from 'vitest';

import {
  GrpcError,
  MessageReader,
  RPC_CODES,
  encodeMessage,
  isTransient,
  rpcCodeFromWire,
  statusOf,
  type RpcCode,
} from './grpc.js';

const bytes = (...values: number[]): Uint8Array => Uint8Array.from(values);

function framed(flag: number, payload: Uint8Array): Buffer {
  const head = Buffer.alloc(5);
  head[0] = flag;
  head.writeUInt32BE(payload.length, 1);
  return Buffer.concat([head, payload]);
}

describe('a gRPC message', () => {
  it('is its bytes behind a zero flag and their length', () => {
    expect([...encodeMessage(bytes(7, 8, 9))]).toEqual([0, 0, 0, 0, 3, 7, 8, 9]);
  });

  it('may be empty', () => {
    expect([...encodeMessage(bytes())]).toEqual([0, 0, 0, 0, 0]);
  });

  it('is read back whole from one chunk', () => {
    const reader = new MessageReader(1024);
    expect(reader.push(framed(0, bytes(1, 2))).map((m) => [...m])).toEqual([[1, 2]]);
  });

  it('is read from a chunk that holds several, and from the rest of one that was cut', () => {
    const reader = new MessageReader(1024);
    const both = Buffer.concat([framed(0, bytes(1)), framed(0, bytes(2, 3))]);
    expect(reader.push(both.subarray(0, 7)).map((m) => [...m])).toEqual([[1]]);
    expect(reader.push(both.subarray(7)).map((m) => [...m])).toEqual([[2, 3]]);
  });

  it('is read when the bytes arrive one at a time', () => {
    const reader = new MessageReader(1024);
    const read: number[][] = [];
    for (const byte of framed(0, bytes(5, 6))) {
      read.push(...reader.push(Buffer.from([byte])).map((m) => [...m]));
    }
    expect(read).toEqual([[5, 6]]);
  });

  it('is read empty', () => {
    expect(new MessageReader(1024).push(framed(0, bytes())).map((m) => m.length)).toEqual([0]);
  });

  it('is refused when it is compressed', () => {
    expect(() => new MessageReader(1024).push(framed(1, bytes(1)))).toThrow(
      new GrpcError('a message is compressed, which the sdk neither asks for nor reads'),
    );
  });

  it('is refused when its flag is anything else', () => {
    expect(() => new MessageReader(1024).push(framed(2, bytes(1)))).toThrow(
      new GrpcError('a message carries the flag 2, which is none a message has'),
    );
  });

  it('is refused when it is over the limit, before its bytes arrive', () => {
    const head = Buffer.alloc(5);
    head.writeUInt32BE(1025, 1);
    expect(() => new MessageReader(1024).push(head)).toThrow(
      new GrpcError('a message of 1025 bytes is over the 1024 bytes the client takes'),
    );
  });

  it('is read when it is exactly the limit', () => {
    expect(new MessageReader(3).push(framed(0, bytes(1, 2, 3)))).toHaveLength(1);
  });

  it('is cut when the stream ended in the middle of it', () => {
    const reader = new MessageReader(1024);
    reader.push(framed(0, bytes(1, 2)).subarray(0, 6));
    expect(reader.hasPartialMessage()).toBe(true);
  });

  it('leaves nothing partial after a whole one', () => {
    const reader = new MessageReader(1024);
    reader.push(framed(0, bytes(1, 2)));
    expect(reader.hasPartialMessage()).toBe(false);
  });
});

describe('the status of an rpc', () => {
  const closure = (change: object) => ({
    neverWritten: false,
    remoteReset: false,
    resetCode: 0,
    grpcStatus: undefined,
    grpcMessage: undefined,
    httpStatus: 200,
    ...change,
  });

  it('is the gRPC status the node trailed, with its message', () => {
    expect(statusOf(closure({ grpcStatus: 14, grpcMessage: 'draining' }))).toEqual({
      code: 'UNAVAILABLE',
      message: 'draining',
    });
  });

  it('has an empty message when the node sent none', () => {
    expect(statusOf(closure({ grpcStatus: 0 }))).toEqual({ code: 'OK', message: '' });
  });

  it('is the gRPC status even when the HTTP status says otherwise', () => {
    expect(statusOf(closure({ grpcStatus: 16, httpStatus: 401 }))?.code).toBe('UNAUTHENTICATED');
  });

  it('is none when the response ended without one', () => {
    expect(statusOf(closure({}))).toBeUndefined();
  });

  it('is none when the stream was reset before any response', () => {
    expect(
      statusOf(closure({ httpStatus: undefined, remoteReset: true, resetCode: 2 })),
    ).toBeUndefined();
  });

  it.each<[number, RpcCode]>([
    [400, 'INTERNAL'],
    [401, 'UNAUTHENTICATED'],
    [403, 'PERMISSION_DENIED'],
    [404, 'UNIMPLEMENTED'],
    [429, 'UNAVAILABLE'],
    [502, 'UNAVAILABLE'],
    [503, 'UNAVAILABLE'],
    [504, 'UNAVAILABLE'],
    [500, 'UNKNOWN'],
    [418, 'UNKNOWN'],
  ])('is mapped from the HTTP status %i when no gRPC status came', (httpStatus, code) => {
    expect(statusOf(closure({ httpStatus }))).toEqual({
      code,
      message: `the node answered HTTP ${String(httpStatus)}`,
    });
  });
});

describe('a status code', () => {
  it('has the number the protocol gives it and a name', () => {
    expect(RPC_CODES).toHaveLength(17);
    expect(rpcCodeFromWire(0)).toBe('OK');
    expect(rpcCodeFromWire(3)).toBe('INVALID_ARGUMENT');
    expect(rpcCodeFromWire(14)).toBe('UNAVAILABLE');
    expect(rpcCodeFromWire(16)).toBe('UNAUTHENTICATED');
  });

  it('is UNKNOWN for a number no status has', () => {
    expect(rpcCodeFromWire(17)).toBe('UNKNOWN');
    expect(rpcCodeFromWire(-1)).toBe('UNKNOWN');
    expect(rpcCodeFromWire(1.5)).toBe('UNKNOWN');
  });

  it.each(RPC_CODES.map((code, wire) => [wire, code] as const))(
    'maps %i both ways',
    (wire, code) => {
      expect(rpcCodeFromWire(wire)).toBe(code);
      expect(RPC_CODES.indexOf(code)).toBe(wire);
    },
  );
});

describe('the statuses a try may pass', () => {
  it.each([
    ['CANCELLED', true],
    ['UNKNOWN', true],
    ['DEADLINE_EXCEEDED', true],
    ['RESOURCE_EXHAUSTED', true],
    ['ABORTED', true],
    ['INTERNAL', true],
    ['UNAVAILABLE', true],
    ['OK', false],
    ['INVALID_ARGUMENT', false],
    ['NOT_FOUND', false],
    ['ALREADY_EXISTS', false],
    ['PERMISSION_DENIED', false],
    ['FAILED_PRECONDITION', false],
    ['OUT_OF_RANGE', false],
    ['UNIMPLEMENTED', false],
    ['DATA_LOSS', false],
    ['UNAUTHENTICATED', false],
  ] as const)('%s is transient: %s', (code, transient) => {
    expect(isTransient(code)).toBe(transient);
  });
});
