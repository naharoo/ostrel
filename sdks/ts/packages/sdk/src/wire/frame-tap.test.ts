import { describe, expect, it } from 'vitest';

import { FrameTap, FrameTapError } from './frame-tap.js';

const PREFACE = Buffer.from('PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n', 'latin1');
const HEADERS = 1;
const RST_STREAM = 3;
const SETTINGS = 4;
const GOAWAY = 7;

function frame(type: number, streamId: number, payload: Buffer = Buffer.alloc(0)): Buffer {
  const header = Buffer.alloc(9);
  header.writeUIntBE(payload.length, 0, 3);
  header[3] = type;
  header.writeUInt32BE(streamId, 5);
  return Buffer.concat([header, payload]);
}

function code(value: number): Buffer {
  const payload = Buffer.alloc(4);
  payload.writeUInt32BE(value);
  return payload;
}

function goAway(lastStreamId: number, errorCode: number): Buffer {
  const payload = Buffer.alloc(8);
  payload.writeUInt32BE(lastStreamId, 0);
  payload.writeUInt32BE(errorCode, 4);
  return frame(GOAWAY, 0, payload);
}

function outbound(...frames: Buffer[]): Buffer {
  return Buffer.concat([PREFACE, ...frames]);
}

describe('the headers the connection took', () => {
  it('knows no stream before a byte is written', () => {
    expect(new FrameTap().wroteHeaders(1)).toBe(false);
  });

  it('records the stream of a HEADERS frame after the preface and the settings', () => {
    const tap = new FrameTap();
    tap.feedOutbound(outbound(frame(SETTINGS, 0), frame(HEADERS, 1)));
    expect(tap.wroteHeaders(1)).toBe(true);
    expect(tap.wroteHeaders(3)).toBe(false);
  });

  it('records a HEADERS frame whose bytes arrive one at a time', () => {
    const tap = new FrameTap();
    for (const byte of outbound(frame(HEADERS, 5, Buffer.from('abc')))) {
      tap.feedOutbound(Buffer.from([byte]));
    }
    expect(tap.wroteHeaders(5)).toBe(true);
  });

  it('does not record a HEADERS frame before all its bytes were written', () => {
    const tap = new FrameTap();
    const bytes = outbound(frame(HEADERS, 7, Buffer.from('abcdef')));
    tap.feedOutbound(bytes.subarray(0, bytes.length - 1));
    expect(tap.wroteHeaders(7)).toBe(false);
    tap.feedOutbound(bytes.subarray(bytes.length - 1));
    expect(tap.wroteHeaders(7)).toBe(true);
  });

  it('does not record the DATA or RST_STREAM of a stream as its headers', () => {
    const tap = new FrameTap();
    tap.feedOutbound(outbound(frame(0, 9, Buffer.from('x')), frame(RST_STREAM, 9, code(8))));
    expect(tap.wroteHeaders(9)).toBe(false);
  });

  it('records every stream of a chunk that holds several frames', () => {
    const tap = new FrameTap();
    tap.feedOutbound(outbound(frame(HEADERS, 1), frame(HEADERS, 3), frame(HEADERS, 5)));
    expect([1, 3, 5].map((id) => tap.wroteHeaders(id))).toEqual([true, true, true]);
  });

  it('refuses a connection that does not begin with the client preface', () => {
    const tap = new FrameTap();
    expect(() => {
      tap.feedOutbound(Buffer.from('GET / HTTP/1.1\r\n\r\nxxxxxxxxxxxxxxxxxxxxxxxxxxxx'));
    }).toThrowError(new FrameTapError('the connection does not begin with the HTTP/2 client preface'));
  });

  it('accepts the preface split across writes', () => {
    const tap = new FrameTap();
    const bytes = outbound(frame(HEADERS, 1));
    tap.feedOutbound(bytes.subarray(0, 10));
    tap.feedOutbound(bytes.subarray(10));
    expect(tap.wroteHeaders(1)).toBe(true);
  });
});

describe('what the peer sent', () => {
  it('records the code of a RST_STREAM of a stream', () => {
    const tap = new FrameTap();
    tap.feedInbound(frame(RST_STREAM, 3, code(7)));
    expect(tap.remoteReset(3)).toBe(7);
    expect(tap.remoteReset(1)).toBeUndefined();
  });

  it('keeps the first reset of a stream', () => {
    const tap = new FrameTap();
    tap.feedInbound(Buffer.concat([frame(RST_STREAM, 3, code(7)), frame(RST_STREAM, 3, code(2))]));
    expect(tap.remoteReset(3)).toBe(7);
  });

  it('reads a RST_STREAM split across reads', () => {
    const tap = new FrameTap();
    const bytes = frame(RST_STREAM, 1, code(2));
    tap.feedInbound(bytes.subarray(0, 4));
    expect(tap.remoteReset(1)).toBeUndefined();
    tap.feedInbound(bytes.subarray(4));
    expect(tap.remoteReset(1)).toBe(2);
  });

  it('records a GOAWAY with the last stream it processed and its code', () => {
    const tap = new FrameTap();
    expect(tap.goAway()).toBeUndefined();
    tap.feedInbound(Buffer.concat([frame(SETTINGS, 0), goAway(3, 0)]));
    expect(tap.goAway()).toEqual({ lastStreamId: 3, errorCode: 0 });
  });

  it('ignores the frames it does not track', () => {
    const tap = new FrameTap();
    tap.feedInbound(Buffer.concat([frame(SETTINGS, 0), frame(HEADERS, 1), frame(0, 1, Buffer.from('x'))]));
    expect(tap.remoteReset(1)).toBeUndefined();
    expect(tap.goAway()).toBeUndefined();
  });

  it('refuses a RST_STREAM whose payload is not four bytes', () => {
    const tap = new FrameTap();
    expect(() => {
      tap.feedInbound(frame(RST_STREAM, 1, Buffer.from([0, 0])));
    }).toThrowError(new FrameTapError('a RST_STREAM frame carries 2 bytes, not 4'));
  });

  it('refuses a GOAWAY shorter than eight bytes', () => {
    const tap = new FrameTap();
    expect(() => {
      tap.feedInbound(frame(GOAWAY, 0, Buffer.from([0, 0, 0, 1])));
    }).toThrowError(new FrameTapError('a GOAWAY frame carries 4 bytes, fewer than 8'));
  });
});
