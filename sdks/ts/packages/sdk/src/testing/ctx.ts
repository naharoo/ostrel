import { Identity } from '../responder/ctx.js';
import { CtxImpl, ProgressSlot, Stop, type CallDetails } from '../responder/ctx.js';
import { recordingLog, type RecordingLog } from './recording-log.js';

export const CALL = 'c_01890a5d-ac96-774b-bcce-b302099a8057';

export function details(changes: Partial<CallDetails> = {}): CallDetails {
  return {
    attempt: { callId: CALL, branch: '', attempt: 2 },
    deadlineMs: 1_700_000_005_000,
    attemptDeadlineMs: undefined,
    declaredErrors: ['acme.v1.Gone'],
    requestType: 'acme.v1.Request',
    responseType: 'acme.v1.Response',
    idempotencyKey: undefined,
    metadata: new Map([['x-k', 'v']]),
    client: new Identity('client-1', new Map([['team', 'a']]), undefined),
    user: undefined,
    tenant: '',
    forwardedToken: undefined,
    trace: undefined,
    ...changes,
  };
}

export interface MadeCtx {
  readonly ctx: CtxImpl;
  readonly stop: Stop;
  readonly slot: ProgressSlot;
  readonly wakes: { count: number };
  readonly log: RecordingLog;
}

/** A context of an invocation as a handler gets one, with what a test watches of it. */
export function madeCtx(changes: Partial<CallDetails> = {}): MadeCtx {
  const stop = new Stop();
  const wakes = { count: 0 };
  const log = recordingLog();
  const slot = new ProgressSlot(() => {
    wakes.count += 1;
  });
  return { ctx: new CtxImpl(details(changes), stop, slot, log), stop, slot, wakes, log };
}
