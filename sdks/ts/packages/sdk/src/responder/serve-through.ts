import type { Handlers } from '../ops.js';
import { openSession } from '../wire/session-stream.js';
import type { Gateway } from '../wire/gateway.js';
import { RESPONDER_CAPABILITIES } from './frames.js';
import { Serve } from './serve.js';

/** A responder of the handlers that serves through the Session of the gateway. */
export function serveThrough(gateway: Gateway, handlers: Handlers): Serve {
  const link = gateway.sessionLink;
  const capabilities = RESPONDER_CAPABILITIES.join(',');
  return new Serve(
    {
      time: gateway.time,
      bounds: gateway.bounds,
      backoff: gateway.backoff,
      tokens: link.tokens,
      open: (hello, boundMs) => openSession(link, hello, capabilities, boundMs),
    },
    handlers,
  );
}
