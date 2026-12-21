import { expect } from 'vitest';

import {
  OstrelCallError,
  type Interruption,
  type ProtocolViolation,
  type StreamBroken,
} from '../outcome.js';

/** The failure of a call as a caller reads it, with the fields every one of them has. */
export function ostrelFailure(fields: Record<string, unknown>): Record<string, unknown> {
  return { kind: 'ostrel', attempts: 0, ...fields };
}

/** The failure of a call the sdk refused before sending it, for the reason `why`. */
export function refusedFor(why: string): Record<string, unknown> {
  return ostrelFailure({
    code: 'REJECTED',
    rejectReason: 'INVALID_ARGUMENT',
    executed: 'no',
    detail: `the sdk refused the request before sending it: ${why}`,
    interruption: { kind: 'invalid_request', cause: undefined },
  });
}

/** The failure a call threw, once it rejected with the error that carries one. */
export async function thrownFailure(rejecting: Promise<unknown>): Promise<unknown> {
  const thrown = await rejecting.then(
    () => {
      throw new Error('the call was to throw');
    },
    (error: unknown) => error,
  );
  expect(thrown).toBeInstanceOf(OstrelCallError);
  return (thrown as OstrelCallError).failure;
}

function causeOf(cause: StreamBroken): Record<string, unknown> {
  return { kind: cause.kind, code: cause.code };
}

/** A streaming call the sdk ended because its stream broke, which a streaming call is never recovered from. */
export function streamLost(cause: StreamBroken): Record<string, unknown> {
  return ostrelFailure({
    code: 'STREAM_INTERRUPTED',
    executed: 'unknown',
    detail: `the call's stream broke, and a streaming call is never recovered: ${cause.message}`,
    interruption: { kind: 'stream_lost', cause: causeOf(cause) },
  });
}

/** A call whose stream broke before Ostrel accepted it, which may have admitted it already. */
export function brokeBeforeAccepted(cause: StreamBroken): Record<string, unknown> {
  return ostrelFailure({
    code: 'UNAVAILABLE',
    executed: 'unknown',
    detail: `the call's stream broke before Ostrel accepted the call, which may have admitted it already: ${cause.message}`,
    interruption: { kind: 'before_accepted', cause: causeOf(cause) },
  });
}

/** A call every sending of which was proven never written, so no node ran it. */
export function neverSent(cause: StreamBroken): Record<string, unknown> {
  return ostrelFailure({
    code: 'UNAVAILABLE',
    executed: 'no',
    detail: `the call could not be sent to a node: ${cause.message}`,
    interruption: { kind: 'before_accepted', cause: causeOf(cause) },
  });
}

/** A call the sdk ended because the gateway broke the call protocol. */
export function protocolBroken(violation: ProtocolViolation): Record<string, unknown> {
  return ostrelFailure({
    code: 'INTERNAL',
    executed: 'unknown',
    detail: `the gateway broke the call protocol: ${violation.message}`,
    interruption: { kind: 'protocol', cause: { kind: violation.kind, code: undefined } },
  });
}

/** A call whose result the sdk could not read, which the responder said it executed as `executed`. */
export function unreadable(executed: string): Record<string, unknown> {
  return ostrelFailure({
    code: 'INTERNAL',
    executed,
    detail: expect.any(String) as string,
    detailCode: 'INVALID_RESPONSE',
    interruption: { kind: 'unreadable_response', cause: undefined },
  });
}

/** The messages of an error and of its causes, joined as the detail of a failure holds them. */
export function chainOf(error: Error): string {
  const messages: string[] = [];
  for (let level: unknown = error; level instanceof Error; level = level.cause) {
    messages.push(level.message);
  }
  return messages.join(': ');
}

/** The failure of a call the sdk ended in the place of a final frame: what stood in, and nothing the gateway decided. */
export function endedBy(
  interruption: Interruption,
  code: string,
  executed: string,
  rejectReason?: string,
  detailCode = '',
): Record<string, unknown> {
  return {
    code,
    executed,
    rejectReason,
    detail: chainOf(interruption),
    detailCode,
    attempts: 0,
    retryAfterMs: undefined,
    quotaLimit: undefined,
    interruption,
  };
}
