import { describe, expect, it } from 'vitest';

import { bounded } from '../testing/bounded.js';
import { cleanAfterEach, cleanups } from '../testing/gateway-rig.js';
import { ScriptedPeer } from '../testing/scripted-peer.js';
import { Connection } from './connection.js';

cleanAfterEach();

const WINDOW_BYTES = 65_535;

async function opened(): Promise<{
  connection: Connection;
  peer: ScriptedPeer;
}> {
  const peer = await ScriptedPeer.start();
  cleanups.push(() => peer.stop());
  const connection = await Connection.open({ host: '127.0.0.1', port: peer.port });
  cleanups.push(() => {
    connection.close();
  });
  return { connection, peer };
}

describe('a write that must wait for the window of its stream', () => {
  it('is settled only once the peer has read enough to open the window again', async () => {
    const { connection, peer } = await opened();
    const wire = connection.request('/ostrel.gateway.v1.Gateway/Invoke', {});
    const arrived = await bounded('the stream', peer.nextStream());
    arrived.hold();
    let settled = false;
    const writing = wire.send(new Uint8Array(3 * WINDOW_BYTES)).then(() => {
      settled = true;
    });

    await bounded('the window to be filled', connection.frames.dataWritten(wire.id, WINDOW_BYTES));
    expect(connection.frames.dataBytesWritten(wire.id)).toBe(WINDOW_BYTES);
    expect(settled).toBe(false);

    arrived.release();
    await bounded('the write to settle', writing);
    expect(settled).toBe(true);
    await bounded('the bytes already written', connection.frames.dataWritten(wire.id, 1));
    await bounded('the whole body', arrived.untilBodyBytes(3 * WINDOW_BYTES));
    expect(connection.frames.dataBytesWritten(wire.id)).toBe(3 * WINDOW_BYTES);
  });

  it('is settled at once where the window has room for it', async () => {
    const { connection, peer } = await opened();
    const wire = connection.request('/ostrel.gateway.v1.Gateway/Invoke', {});
    await bounded('the stream', peer.nextStream());

    await bounded('the write', wire.send(new Uint8Array(10)));

    expect(connection.frames.dataBytesWritten(wire.id)).toBe(10);
  });

  it('is settled where the stream is reset under it, and not left waiting for a window that never opens', async () => {
    const { connection, peer } = await opened();
    const wire = connection.request('/ostrel.gateway.v1.Gateway/Invoke', {});
    const arrived = await bounded('the stream', peer.nextStream());
    arrived.hold();
    const writing = wire.send(new Uint8Array(3 * WINDOW_BYTES));
    await bounded('the window to be filled', connection.frames.dataWritten(wire.id, WINDOW_BYTES));

    arrived.reset(8);

    await bounded('the write to settle', writing);
    expect(await bounded('the closure', wire.closed)).toEqual({
      neverWritten: false,
      remoteReset: true,
      resetCode: 8,
      grpcStatus: undefined,
      grpcMessage: undefined,
      httpStatus: undefined,
    });
  });
});
