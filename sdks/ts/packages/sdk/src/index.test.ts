import { describe, expect, it } from 'vitest';

import * as sdk from './index.js';

describe('the identity of the runtime', () => {
  it('names itself ostrel-ts on the wire', () => {
    expect(sdk.SDK_NAME).toBe('ostrel-ts');
  });
});

describe('the surface of the runtime', () => {
  it('is what the stubs, the callers and the configuration use, and nothing else', () => {
    expect(Object.keys(sdk).sort()).toEqual(
      [
        'Bounds',
        'BoundsError',
        'ClientId',
        'ClientSecret',
        'ConfigError',
        'Endpoint',
        'EndpointError',
        'Ostrel',
        'OstrelCallError',
        'PrivateKey',
        'PrivateKeyError',
        'SDK_NAME',
        'SDK_VERSION',
        'StreamSendError',
        'TokenError',
        'broadcastOp',
        'bytesFromBase64',
        'channelHandler',
        'channelOp',
        'connect',
        'declared',
        'handlers',
        'requestStreamHandler',
        'requestStreamOp',
        'requireRuntime',
        'streamRequestHandler',
        'streamRequestOp',
        'unaryHandler',
        'unaryOp',
        'Attributes',
        'CancelledError',
        'ForwardedToken',
        'Identity',
        'IncomingError',
        'Ready',
        'SendError',
        'Serve',
        'ServeError',
        'consoleLog',
      ].sort(),
    );
  });
});
