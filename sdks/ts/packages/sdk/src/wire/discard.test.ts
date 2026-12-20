import { describe, expect, it } from 'vitest';

import { bounded } from '../testing/bounded.js';
import { accepted } from '../testing/frames.js';
import { cleanAfterEach, cleanups } from '../testing/gateway-rig.js';
import { ScriptedPeer } from '../testing/scripted-peer.js';
import { Connection } from './connection.js';

cleanAfterEach();

describe('a stream that is discarded', () => {
  it('ends its request at once, and closes without a reset once the peer has finished, though nobody read the response', async () => {
    const peer = await ScriptedPeer.start();
    cleanups.push(() => peer.stop());
    const connection = await Connection.open({ host: '127.0.0.1', port: peer.port });
    cleanups.push(() => {
      connection.close();
    });
    const wire = connection.request('/ostrel.gateway.v1.Gateway/Invoke', {});
    const arrived = await bounded('the stream', peer.nextStream());
    arrived.open();
    arrived.write(accepted());

    wire.discard();

    await bounded('the end of the request', arrived.requestEnded);
    let closed = false;
    void wire.closed.then(() => {
      closed = true;
    });
    await bounded('the round trip', arrived.roundTrip());
    expect(closed).toBe(false);

    arrived.finish(0);
    const closure = await bounded('the closure', wire.closed);

    expect(closure).toEqual({
      neverWritten: false,
      remoteReset: false,
      resetCode: 0,
      grpcStatus: 0,
      grpcMessage: undefined,
      httpStatus: 200,
    });
  });
});
