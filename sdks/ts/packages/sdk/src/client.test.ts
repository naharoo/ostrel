import { create } from '@bufbuild/protobuf';
import { DurationSchema } from '@bufbuild/protobuf/wkt';
import { describe, expect, it } from 'vitest';
import { Executed as WireExecuted } from './wire/gen/ostrel/gateway/v1/gateway_pb.js';

import { Client, type Started } from './client.js';
import { retryOf } from './handle.js';
import { Failure, Interruption, ProtocolViolation, StreamBroken } from './outcome.js';
import { RpcFailed, STREAM_CAPABILITIES } from './wire/gateway.js';
import { prepareCall, type CallDeps, type PreparedCall } from './call.js';
import type { Completion } from './outcome.js';
import { unaryOp, type CallOptions, type DeclaredErrors, type OpSpec } from './ops.js';
import { bounded } from './testing/bounded.js';
import {
  CALL_ID,
  accepted,
  completed,
  decodeOf,
  ended,
  progress,
  serverFrame,
} from './testing/frames.js';
import { endedBy } from './testing/failures.js';
import { cleanAfterEach, rig, type Rig } from './testing/gateway-rig.js';
import type { ManualTime } from './testing/manual-time.js';
import type { PeerStream } from './testing/scripted-peer.js';
import { waits } from './time.js';
import {
  AttachClientFrameSchema,
  AttachHeaderSchema,
  CallStatusSchema,
  CancelResponseSchema,
  CancelRequestSchema,
  GetCallRequestSchema,
  CallState,
  GetCallRequestSchema as RequestSchema,
  InvokeClientFrameSchema,
  OutcomeCode,
  type CallHeader,
  type GetCallRequest,
  type CallStatus,
} from './wire/gen/ostrel/gateway/v1/gateway_pb.js';
import { encodeOf } from './testing/frames.js';
import type { Wait } from './time.js';
import { TokenError } from './token.js';

cleanAfterEach();

const NO_ERRORS: DeclaredErrors<never> = { decode: () => undefined, encode: (error) => error };
const ID = 'acme.orders.v1.Orders/Create';
const OTHER_CALL = 'c_01890a5d-ac96-774b-bcce-b302099a8058';
const deps: CallDeps = { generateKey: () => 'key-1', generateRequestId: () => 'request-1' };

type Spec = OpSpec<GetCallRequest, CallStatus, never>;

function call(options?: CallOptions, change: Partial<Spec> = {}): PreparedCall {
  const spec: Spec = {
    id: ID,
    contentHash: 'sha256:abc',
    requestType: 'ostrel.gateway.v1.GetCallRequest',
    request: RequestSchema,
    response: CallStatusSchema,
    errors: NO_ERRORS,
    ...change,
  };
  return prepareCall(unaryOp(spec), create(RequestSchema, { callId: CALL_ID }), options, deps);
}

const keyed = (options?: CallOptions): PreparedCall =>
  call(options, { atLeastOnce: true, keying: 'generated' });

interface World extends Rig {
  readonly client: Client;
}

async function world(options: Parameters<typeof rig>[0] = {}): Promise<World> {
  const rigged = await rig(options);
  return { ...rigged, client: new Client(rigged.gateway) };
}

async function stream(peer: Rig['peer']): Promise<PeerStream> {
  return bounded('the stream', peer.nextStream());
}

async function accepting(peer: Rig['peer'], frame = accepted()): Promise<PeerStream> {
  const arrived = await stream(peer);
  arrived.open();
  arrived.write(frame);
  return arrived;
}

async function invokeHeader(arrived: PeerStream): Promise<CallHeader> {
  const frame = decodeOf(
    InvokeClientFrameSchema,
    await bounded('the header', arrived.nextRequest()),
  );
  if (frame.frame.case !== 'header') {
    throw new Error('the first frame of an Invoke is no header');
  }
  return frame.frame.value;
}

async function afterWaiting(manual: ManualTime, wait: Wait, ms: number): Promise<void> {
  await bounded('the wait to be asleep', manual.untilAsleep(wait, 1));
  expect(manual.due(wait)).toEqual([manual.now() + ms]);
  manual.advance(ms);
}

/** What the stream of a call broke with, as the failure holds it apart from the words it says it in. */
function breakOf(failure: unknown): { kind: string; code: string | undefined } {
  if (!(failure instanceof Failure) || !(failure.interruption?.cause instanceof StreamBroken)) {
    throw new Error('the failure was to be a break of the stream of the call');
  }
  return { kind: failure.interruption.cause.kind, code: failure.interruption.cause.code };
}

/** Which way the gateway broke the call protocol, as the failure holds it apart from the words it says it in. */
function violationOf(failure: unknown): string {
  if (
    !(failure instanceof Failure) ||
    !(failure.interruption?.cause instanceof ProtocolViolation)
  ) {
    throw new Error('the failure was to be a violation of the call protocol');
  }
  return failure.interruption.cause.kind;
}

function failureOf<T>(started: Started<T>): unknown {
  if (started.ok) {
    throw new Error('the call was started, though it was to fail');
  }
  return started.failure;
}

function runningOf(started: Awaited<ReturnType<Client['start']>>) {
  if (!started.ok) {
    throw new Error('the call is not running');
  }
  return started.value;
}

function attachedOf(attached: Awaited<ReturnType<Client['attach']>>) {
  if (!attached.ok || !attached.value.running) {
    throw new Error('the call is not running');
  }
  return attached.value.handle;
}

function completionOf(completion: Completion): unknown {
  return completion.kind === 'failed' ? completion.failure : completion;
}

const NEVER_REACHED = 'the connection ended before the node answered';

describe('a call that is started', () => {
  it('is the handle of the call once Ostrel accepted it', async () => {
    const { client, peer } = await world();
    const starting = client.start(call());
    await accepting(peer, accepted({ attached: true, deadlineMs: 1_700_000_090_000 }));
    const handle = runningOf(await bounded('the start', starting));
    expect(handle).toMatchObject({
      callId: CALL_ID,
      deadlineMs: 1_700_000_090_000,
      attached: true,
      deprecated: false,
    });
  });

  it('is how it ended where the gateway ended it before accepting it', async () => {
    const { client, peer } = await world();
    const starting = client.start(call());
    const arrived = await stream(peer);
    arrived.open();
    arrived.write(
      ended(OutcomeCode.THROTTLED, { executed: WireExecuted.NO, retryAfter: { seconds: 2n } }),
    );
    const started = await bounded('the start', starting);
    expect(started).toEqual({
      ok: false,
      failure: {
        code: 'THROTTLED',
        executed: 'no',
        rejectReason: undefined,
        detail: '',
        detailCode: '',
        attempts: 0,
        retryAfterMs: 2_000,
        quotaLimit: undefined,
        interruption: undefined,
      },
    });
  });

  it('is a violation where the call is decided before it is accepted', async () => {
    const { client, peer } = await world();
    const starting = client.start(call());
    await accepting(peer, completed(Uint8Array.from([1])));
    expect(failureOf(await bounded('the start', starting))).toEqual(
      endedBy(
        Interruption.protocol(ProtocolViolation.completedBeforeAccepted()),
        'INTERNAL',
        'unknown',
      ),
    );
  });

  it.each([
    ['an item', serverFrame({ frame: { case: 'item', value: {} } }), 'unexpected_frame'],
    ['credits', serverFrame({ frame: { case: 'credits', value: {} } }), 'unexpected_frame'],
    ['progress', progress(10, 'x'), 'before_accepted'],
    [
      'a branch',
      serverFrame({ frame: { case: 'branch', value: { group: 'g' } } }),
      'before_accepted',
    ],
    ['the final frame', completed(Uint8Array.from([1])), 'completed_before_accepted'],
  ])(
    'is the violation of its own kind where %s comes before the call is accepted',
    async (_what, frame, kind) => {
      const { client, peer } = await world();
      const starting = client.start(call());
      await accepting(peer, frame);
      expect(violationOf(failureOf(await bounded('the start', starting)))).toBe(kind);
    },
  );

  it.each([
    ['an item', serverFrame({ frame: { case: 'item', value: {} } }), 'unexpected_frame'],
    ['credits', serverFrame({ frame: { case: 'credits', value: {} } }), 'unexpected_frame'],
    ['progress', progress(10, 'x'), 'before_accepted'],
    [
      'a branch',
      serverFrame({ frame: { case: 'branch', value: { group: 'g' } } }),
      'before_accepted',
    ],
  ])(
    'is the violation of its own kind where %s comes before the attach is accepted',
    async (_what, frame, kind) => {
      const w = await world();
      const attaching = w.client.attach(CALL_ID, {});
      await accepting(w.peer, frame);
      expect(violationOf(failureOf(await bounded('the attach', attaching)))).toBe(kind);
    },
  );

  it.each([
    ['progress', progress(10, 'x'), ProtocolViolation.beforeAccepted('progress')],
    [
      'a branch',
      serverFrame({ frame: { case: 'branch', value: { group: 'g' } } }),
      ProtocolViolation.beforeAccepted('a branch result'),
    ],
  ])(
    'is a violation where %s comes before the call is accepted',
    async (_what, frame, violation) => {
      const { client, peer } = await world();
      const starting = client.start(call());
      await accepting(peer, frame);
      expect(failureOf(await bounded('the start', starting))).toEqual(
        endedBy(Interruption.protocol(violation), 'INTERNAL', 'unknown'),
      );
    },
  );

  it('is a violation where the accepted frame holds no call', async () => {
    const { client, peer } = await world();
    const starting = client.start(call());
    await accepting(peer, accepted({ callId: 'nope' }));
    expect(failureOf(await bounded('the start', starting))).toEqual(
      endedBy(
        Interruption.protocol(ProtocolViolation.acceptedNotACallId('nope')),
        'INTERNAL',
        'unknown',
      ),
    );
  });

  it('is refused as rejected, nothing run, where the client has no token', async () => {
    const { client, peer, tokens } = await world();
    tokens.failure = TokenError.unreachable('down');
    const failure = failureOf(await bounded('the start', client.start(call())));
    expect(failure).toEqual(
      endedBy(
        Interruption.unauthenticated(TokenError.unreachable('down')),
        'REJECTED',
        'no',
        'UNAUTHENTICATED',
      ),
    );
    expect(peer.streamsReceived).toBe(0);
  });
});

describe('a call that is not keyed', () => {
  it('is sent once where its stream closes before it is accepted, and it may have been run', async () => {
    const { client, peer } = await world();
    const starting = client.start(call());
    const arrived = await stream(peer);
    arrived.open();
    arrived.finish(0);
    expect(failureOf(await bounded('the start', starting))).toEqual(
      endedBy(Interruption.beforeAccepted(StreamBroken.closed()), 'UNAVAILABLE', 'unknown'),
    );
    expect(peer.streamsReceived).toBe(1);
  });

  it('is sent once where the gateway refuses it with a status', async () => {
    const { client, peer } = await world();
    const starting = client.start(call());
    (await stream(peer)).trailersOnly(14, 'draining');
    expect(failureOf(await bounded('the start', starting))).toEqual(
      endedBy(
        Interruption.beforeAccepted(StreamBroken.rpc('UNAVAILABLE', 'draining')),
        'UNAVAILABLE',
        'unknown',
      ),
    );
    expect(peer.streamsReceived).toBe(1);
  });

  it('is not run, whatever else, where both sendings of it were proven never written', async () => {
    const { client, peer } = await world();
    const starting = client.start(call());
    (await stream(peer)).refuse();
    (await stream(peer)).refuse();
    expect(failureOf(await bounded('the start', starting))).toEqual(
      endedBy(
        Interruption.beforeAccepted(StreamBroken.neverWritten(NEVER_REACHED)),
        'UNAVAILABLE',
        'no',
      ),
    );
    expect(peer.streamsReceived).toBe(2);
  });

  it('is not submitted again where the op does not deliver at least once, whatever key is named', async () => {
    const { client, peer } = await world();
    const starting = client.start(call({ idempotencyKey: 'mine' }, { keying: 'header' }));
    const arrived = await stream(peer);
    arrived.open();
    arrived.finish(0);
    await bounded('the start', starting);
    expect(peer.streamsReceived).toBe(1);
  });

  it('is not submitted again where the op delivers at least once but no key is named or made', async () => {
    const { client, peer } = await world();
    const starting = client.start(call(undefined, { atLeastOnce: true, keying: 'header' }));
    const arrived = await stream(peer);
    arrived.open();
    arrived.finish(0);
    await bounded('the start', starting);
    expect(peer.streamsReceived).toBe(1);
  });
});

describe('a call that is keyed', () => {
  it('is submitted again with the key the caller named where the op delivers at least once and takes its key from the header', async () => {
    const { client, peer, manual } = await world();
    const starting = client.start(
      call({ idempotencyKey: 'mine' }, { atLeastOnce: true, keying: 'header' }),
    );
    const first = await stream(peer);
    first.open();
    expect(await invokeHeader(first)).toMatchObject({ idempotencyKey: 'mine' });
    first.finish(0);
    await afterWaiting(manual, waits.resubmissionBackoff, 100);
    const second = await accepting(peer);
    expect(await invokeHeader(second)).toMatchObject({ idempotencyKey: 'mine' });
    expect(runningOf(await bounded('the start', starting)).callId).toBe(CALL_ID);
  });

  it('is submitted again with the same key after a stream that closed before it was accepted, with the time it has left', async () => {
    const { client, peer, manual } = await world();
    const starting = client.start(keyed({ timeoutMs: 30_000 }));
    const first = await stream(peer);
    first.open();
    expect(await invokeHeader(first)).toMatchObject({
      idempotencyKey: 'key-1',
      clientRequestId: 'request-1',
    });
    first.finish(0);
    await afterWaiting(manual, waits.resubmissionBackoff, 100);
    const second = await accepting(peer);
    const header = await invokeHeader(second);
    expect(header).toMatchObject({ idempotencyKey: 'key-1', clientRequestId: 'request-1' });
    expect(header.timeout).toEqual(create(DurationSchema, { seconds: 29n, nanos: 900_000_000 }));
    expect(runningOf(await bounded('the start', starting)).callId).toBe(CALL_ID);
    expect(peer.sessionsOpened).toBe(2);
  });

  it('is submitted again after a call the node moved, and after a node that did not answer', async () => {
    const { client, peer, manual } = await world();
    const starting = client.start(keyed());
    const first = await stream(peer);
    first.open();
    first.write(serverFrame({ frame: { case: 'moved', value: { reason: 'draining' } } }));
    await afterWaiting(manual, waits.resubmissionBackoff, 100);
    await stream(peer);
    await bounded('the bound to be asleep', manual.untilAsleep(waits.rpcAttempt, 1));
    manual.advance(10_000);
    await afterWaiting(manual, waits.resubmissionBackoff, 200);
    await accepting(peer);
    expect(runningOf(await bounded('the start', starting)).callId).toBe(CALL_ID);
  });

  it('is submitted four times in all, waiting longer between each, and then ends as the last break', async () => {
    const { client, peer, manual } = await world();
    const starting = client.start(keyed());
    for (const wait of [100, 200, 400]) {
      const arrived = await stream(peer);
      arrived.open();
      arrived.finish(0);
      await afterWaiting(manual, waits.resubmissionBackoff, wait);
    }
    const last = await stream(peer);
    last.open();
    last.finish(0);
    expect(failureOf(await bounded('the start', starting))).toEqual(
      endedBy(Interruption.beforeAccepted(StreamBroken.closed()), 'UNAVAILABLE', 'unknown'),
    );
    expect(peer.streamsReceived).toBe(4);
    expect(manual.started(waits.resubmissionBackoff)).toBe(3);
  });

  it.each([
    [
      'a status other than UNAVAILABLE',
      (arrived: PeerStream) => {
        arrived.trailersOnly(7, 'no');
      },
    ],
  ])('is not submitted again after %s', async (_what, break_) => {
    const { client, peer } = await world();
    const starting = client.start(keyed());
    break_(await stream(peer));
    await bounded('the start', starting);
    expect(peer.streamsReceived).toBe(1);
  });

  it('is not submitted again after a silence the window of resubmission would not outlast', async () => {
    const { client, peer, manual } = await world();
    const starting = client.start(keyed());
    const arrived = await stream(peer);
    arrived.open();
    await bounded('the silence to be asleep', manual.untilDue(waits.keepaliveSilence, [90_000]));
    manual.advance(90_000);
    expect(failureOf(await bounded('the start', starting))).toEqual(
      endedBy(Interruption.beforeAccepted(StreamBroken.silent(90_000)), 'UNAVAILABLE', 'unknown'),
    );
    expect(peer.streamsReceived).toBe(1);
  });

  it('is not submitted again once the window of a minute has closed, and ends as the break it had', async () => {
    const { client, peer, manual } = await world();
    const starting = client.start(keyed());
    const arrived = await stream(peer);
    arrived.open();
    arrived.finish(0);
    await bounded('the backoff to be asleep', manual.untilAsleep(waits.resubmissionBackoff, 1));
    manual.advance(60_000);
    expect(failureOf(await bounded('the start', starting))).toEqual(
      endedBy(Interruption.beforeAccepted(StreamBroken.closed()), 'UNAVAILABLE', 'unknown'),
    );
    expect(peer.streamsReceived).toBe(1);
  });

  it('is waited for no longer than its own deadline, which the backoff does not outlast', async () => {
    const { client, peer, manual } = await world();
    const starting = client.start(keyed({ timeoutMs: 50 }));
    const arrived = await stream(peer);
    arrived.open();
    await bounded('the deadline to be asleep', manual.untilDue(waits.callDeadline, [50]));
    arrived.finish(0);
    await bounded('the backoff to be asleep', manual.untilDue(waits.resubmissionBackoff, [50]));
    manual.advance(50);
    expect(failureOf(await bounded('the start', starting))).toEqual(
      endedBy(Interruption.deadlinePassed(), 'DEADLINE_EXCEEDED', 'unknown'),
    );
    expect(peer.streamsReceived).toBe(1);
  });

  it('ends as its deadline where a submission is still open when the deadline passes', async () => {
    const { client, peer, manual } = await world();
    const starting = client.start(keyed({ timeoutMs: 2_000 }));
    await stream(peer);
    await bounded('the deadline to be asleep', manual.untilDue(waits.callDeadline, [2_000]));
    manual.advance(2_000);
    expect(failureOf(await bounded('the start', starting))).toEqual(
      endedBy(Interruption.deadlinePassed(), 'DEADLINE_EXCEEDED', 'unknown'),
    );
  });

  it('ends as the break it had where its token is gone for the submission that follows it', async () => {
    const { client, peer, manual, tokens } = await world();
    const starting = client.start(keyed());
    const first = await stream(peer);
    first.open();
    first.finish(0);
    await bounded('the backoff to be asleep', manual.untilAsleep(waits.resubmissionBackoff, 1));
    tokens.failure = TokenError.unreachable('down');
    manual.advance(100);
    expect(failureOf(await bounded('the start', starting))).toEqual(
      endedBy(Interruption.beforeAccepted(StreamBroken.closed()), 'UNAVAILABLE', 'unknown'),
    );
  });

  it('is waited for, in its second submission, no longer than the window of a minute', async () => {
    const { client, peer, manual } = await world();
    const starting = client.start(keyed());
    const first = await stream(peer);
    first.open();
    first.finish(0);
    await afterWaiting(manual, waits.resubmissionBackoff, 100);
    await stream(peer);
    await bounded('the window to be asleep', manual.untilDue(waits.resubmissionWindow, [60_000]));
    manual.advance(59_900);
    expect(failureOf(await bounded('the start', starting))).toEqual(
      endedBy(Interruption.beforeAccepted(StreamBroken.closed()), 'UNAVAILABLE', 'unknown'),
    );
  });
});

describe('what a call that is keyed knows of whether it ran', () => {
  async function refusedTwice(peer: Rig['peer']): Promise<void> {
    (await stream(peer)).refuse();
    (await stream(peer)).refuse();
  }

  it('is that it did not, where every sending of every submission was proven never written', async () => {
    const { client, peer, manual } = await world();
    const starting = client.start(keyed());
    for (const wait of [100, 200, 400]) {
      await refusedTwice(peer);
      await afterWaiting(manual, waits.resubmissionBackoff, wait);
    }
    await refusedTwice(peer);
    expect(failureOf(await bounded('the start', starting))).toEqual(
      endedBy(
        Interruption.beforeAccepted(StreamBroken.neverWritten(NEVER_REACHED)),
        'UNAVAILABLE',
        'no',
      ),
    );
    expect(peer.streamsReceived).toBe(8);
  });

  it('is that it is unknown, though the last sending was proven never written, once an earlier submission may have been written', async () => {
    const { client, peer, manual } = await world();
    const starting = client.start(keyed());
    const written = await stream(peer);
    written.open();
    written.finish(0);
    await afterWaiting(manual, waits.resubmissionBackoff, 100);
    await refusedTwice(peer);
    await afterWaiting(manual, waits.resubmissionBackoff, 200);
    await refusedTwice(peer);
    await afterWaiting(manual, waits.resubmissionBackoff, 400);
    await refusedTwice(peer);
    const failure = failureOf(await bounded('the start', starting));
    expect(failure).toEqual(
      endedBy(
        Interruption.beforeAccepted(StreamBroken.rpc('UNAVAILABLE', NEVER_REACHED)),
        'UNAVAILABLE',
        'unknown',
      ),
    );
    expect(breakOf(failure)).toEqual({ kind: 'rpc', code: 'UNAVAILABLE' });
    expect(peer.streamsReceived).toBe(7);
  });

  it('is that it is unknown where the first submission was never written and a later one may have been', async () => {
    const { client, peer, manual } = await world();
    const starting = client.start(keyed());
    await refusedTwice(peer);
    await afterWaiting(manual, waits.resubmissionBackoff, 100);
    const written = await stream(peer);
    written.open();
    written.finish(0);
    await afterWaiting(manual, waits.resubmissionBackoff, 200);
    await refusedTwice(peer);
    await afterWaiting(manual, waits.resubmissionBackoff, 400);
    await refusedTwice(peer);
    expect(failureOf(await bounded('the start', starting))).toEqual(
      endedBy(
        Interruption.beforeAccepted(StreamBroken.rpc('UNAVAILABLE', NEVER_REACHED)),
        'UNAVAILABLE',
        'unknown',
      ),
    );
  });
});

describe('what a call that is keyed knows of whether it ran, sending by sending', () => {
  it('is unknown where a submission the window of resubmission cut had its header written, though every sending before was never written', async () => {
    const { client, peer, manual } = await world();
    const starting = client.start(keyed());
    (await stream(peer)).refuse();
    (await stream(peer)).refuse();
    await afterWaiting(manual, waits.resubmissionBackoff, 100);
    const cut = await stream(peer);
    await bounded('the header', cut.requestRead);
    await bounded('the window to be asleep', manual.untilDue(waits.resubmissionWindow, [60_000]));
    manual.advance(59_900);
    expect(failureOf(await bounded('the start', starting))).toEqual(
      endedBy(
        Interruption.beforeAccepted(StreamBroken.rpc('UNAVAILABLE', NEVER_REACHED)),
        'UNAVAILABLE',
        'unknown',
      ),
    );
  });

  it('is unknown where a sending the gateway answered UNAUTHENTICATED came before sendings that were never written, in every submission after', async () => {
    const { client, peer, manual } = await world();
    const starting = client.start(keyed());
    (await stream(peer)).trailersOnly(16, 'expired');
    (await stream(peer)).refuse();
    (await stream(peer)).refuse();
    for (const wait of [100, 200, 400]) {
      await afterWaiting(manual, waits.resubmissionBackoff, wait);
      (await stream(peer)).refuse();
      (await stream(peer)).refuse();
    }
    expect(failureOf(await bounded('the start', starting))).toEqual(
      endedBy(
        Interruption.beforeAccepted(StreamBroken.rpc('UNAVAILABLE', NEVER_REACHED)),
        'UNAVAILABLE',
        'unknown',
      ),
    );
  });

  it('is unknown, for a call that is not keyed too, after a sending answered UNAUTHENTICATED and sendings never written', async () => {
    const { client, peer } = await world();
    const starting = client.start(call());
    (await stream(peer)).trailersOnly(16, 'expired');
    (await stream(peer)).refuse();
    (await stream(peer)).refuse();
    expect(failureOf(await bounded('the start', starting))).toEqual(
      endedBy(
        Interruption.beforeAccepted(StreamBroken.rpc('UNAVAILABLE', NEVER_REACHED)),
        'UNAVAILABLE',
        'unknown',
      ),
    );
  });

  it('is sent again after a connection that could not be made, and that sending counts toward none of the submissions', async () => {
    const w = await world();
    w.failDials(1);
    const starting = w.client.start(keyed());
    await accepting(w.peer);
    expect(runningOf(await bounded('the start', starting)).callId).toBe(CALL_ID);
    expect(w.dialed.count).toBe(2);
    expect(w.manual.started(waits.resubmissionBackoff)).toBe(0);
  });
});

describe('a call that is waited on', () => {
  async function running(w: World, options?: CallOptions) {
    const starting = w.client.start(call(options));
    const first = await accepting(w.peer, accepted({ deadlineMs: w.manual.wallMs() + 60_000 }));
    return { handle: runningOf(await bounded('the start', starting)), first };
  }

  it('is how it ended, and the progress its responder reported is delivered once for each change', async () => {
    const w = await world();
    const { handle, first } = await running(w);
    const reports: unknown[] = [];
    const result = handle.result((report) => reports.push(report));
    first.write(progress(10, 'a'));
    first.write(progress(10, 'a'));
    first.write(progress(20, 'a'));
    first.write(progress(10, 'a'));
    first.write(completed(Uint8Array.from([5])));
    const completion = await bounded('the result', result);
    expect(completion).toEqual({
      kind: 'response',
      payload: Buffer.from([5]),
      executed: 'yes',
    });
    expect(reports).toEqual([
      { percent: 10, message: 'a', atMs: undefined },
      { percent: 20, message: 'a', atMs: undefined },
      { percent: 10, message: 'a', atMs: undefined },
    ]);
  });

  it('is how it ended where the responder reported none and nobody asked', async () => {
    const w = await world();
    const { handle, first } = await running(w);
    const result = handle.result();
    first.write(progress(10, 'a'));
    first.write(completed(Uint8Array.from([5])));
    expect(await bounded('the result', result)).toEqual({
      kind: 'response',
      payload: Buffer.from([5]),
      executed: 'yes',
    });
  });

  it('is attached to again with what it has left where its stream broke, and is followed from there', async () => {
    const w = await world();
    const { handle, first } = await running(w);
    const reports: unknown[] = [];
    const result = handle.result((report) => reports.push(report));
    first.write(progress(10, 'a'));
    first.finish(14, 'draining');
    await afterWaiting(w.manual, waits.reattachBackoff, 100);
    const second = await stream(w.peer);
    expect(second.headers[':path']).toBe('/ostrel.gateway.v1.Gateway/Attach');
    const attach = decodeOf(
      AttachClientFrameSchema,
      await bounded('the header', second.nextRequest()),
    );
    expect(attach.frame).toEqual({
      case: 'header',
      value: create(AttachHeaderSchema, {
        callId: CALL_ID,
        timeout: { seconds: 59n, nanos: 900_000_000 },
        expectedOp: '',
      }),
    });
    second.open();
    second.write(accepted({ attached: true, deadlineMs: w.manual.wallMs() + 59_900 }));
    second.write(progress(10, 'a'));
    second.write(progress(30, 'b'));
    second.write(completed(Uint8Array.from([5])));
    expect(await bounded('the result', result)).toEqual({
      kind: 'response',
      payload: Buffer.from([5]),
      executed: 'yes',
    });
    expect(reports).toEqual([
      { percent: 10, message: 'a', atMs: undefined },
      { percent: 30, message: 'b', atMs: undefined },
    ]);
  });

  it('is accepted, and attached to again, where the head, the accepted frame and a failing status came in one write', async () => {
    const w = await world({ relayed: true });
    const starting = w.client.start(call());
    const first = await stream(w.peer);
    w.relay?.arm();
    first.open();
    first.write(accepted());
    first.finish(14, 'gone');
    const handle = runningOf(await bounded('the start', starting));
    expect(w.relay?.releasedFrames.at(-1)).toBeGreaterThanOrEqual(3);
    expect(handle.callId).toBe(CALL_ID);
    const result = handle.result();
    await afterWaiting(w.manual, waits.reattachBackoff, 100);
    const second = await stream(w.peer);
    expect(second.headers[':path']).toBe('/ostrel.gateway.v1.Gateway/Attach');
    second.open();
    second.write(accepted({ attached: true }));
    second.write(completed(Uint8Array.from([5])));
    expect(await bounded('the result', result)).toEqual({
      kind: 'response',
      payload: Buffer.from([5]),
      executed: 'yes',
    });
  });

  it('is attached to again after the wait grows with every stream that broke', async () => {
    const w = await world();
    const { handle, first } = await running(w);
    const result = handle.result();
    first.finish(14);
    await afterWaiting(w.manual, waits.reattachBackoff, 100);
    const second = await stream(w.peer);
    second.open();
    second.write(accepted());
    second.finish(14);
    await afterWaiting(w.manual, waits.reattachBackoff, 200);
    const third = await accepting(w.peer);
    third.write(completed(Uint8Array.from([5])));
    expect(await bounded('the result', result)).toEqual({
      kind: 'response',
      payload: Buffer.from([5]),
      executed: 'yes',
    });
  });

  it('is attached to again where a re-attach is refused with a status a later try may pass', async () => {
    const w = await world();
    const { handle, first } = await running(w);
    const result = handle.result();
    first.finish(14);
    await afterWaiting(w.manual, waits.reattachBackoff, 100);
    (await stream(w.peer)).trailersOnly(14, 'draining');
    await afterWaiting(w.manual, waits.reattachBackoff, 200);
    const third = await accepting(w.peer);
    third.write(completed(Uint8Array.from([5])));
    expect(await bounded('the result', result)).toEqual({
      kind: 'response',
      payload: Buffer.from([5]),
      executed: 'yes',
    });
  });

  it('is attached to again where a re-attach is never written', async () => {
    const w = await world();
    const { handle, first } = await running(w);
    const result = handle.result();
    first.finish(14);
    await afterWaiting(w.manual, waits.reattachBackoff, 100);
    (await stream(w.peer)).refuse();
    await afterWaiting(w.manual, waits.reattachBackoff, 200);
    const third = await accepting(w.peer);
    third.write(completed(Uint8Array.from([5])));
    expect(await bounded('the result', result)).toEqual({
      kind: 'response',
      payload: Buffer.from([5]),
      executed: 'yes',
    });
  });

  it('is attached to again where no node answered a re-attach within the bound of an attempt', async () => {
    const w = await world();
    const { handle, first } = await running(w);
    const result = handle.result();
    first.finish(14);
    await afterWaiting(w.manual, waits.reattachBackoff, 100);
    await stream(w.peer);
    await bounded('the attempt to be asleep', w.manual.untilAsleep(waits.reattachAttempt, 1));
    w.manual.advance(10_000);
    await afterWaiting(w.manual, waits.reattachBackoff, 200);
    const third = await accepting(w.peer);
    third.write(completed(Uint8Array.from([5])));
    expect(await bounded('the result', result)).toEqual({
      kind: 'response',
      payload: Buffer.from([5]),
      executed: 'yes',
    });
  });

  it('ends as unavailable, unknown to have run, where a re-attach is refused with a status that is final', async () => {
    const w = await world();
    const { handle, first } = await running(w);
    const result = handle.result();
    first.finish(14);
    await afterWaiting(w.manual, waits.reattachBackoff, 100);
    (await stream(w.peer)).trailersOnly(5, 'no such call');
    const completion = await bounded('the result', result);
    expect(completionOf(completion)).toEqual(
      endedBy(
        Interruption.reattach(StreamBroken.rpc('NOT_FOUND', 'no such call')),
        'UNAVAILABLE',
        'unknown',
      ),
    );
    expect(breakOf(completionOf(completion))).toEqual({ kind: 'rpc', code: 'NOT_FOUND' });
  });

  it('ends as rejected, unknown to have run, where the token is gone for a re-attach', async () => {
    const w = await world();
    const { handle, first } = await running(w);
    const result = handle.result();
    first.finish(14);
    await afterWaiting(w.manual, waits.reattachBackoff, 100);
    w.tokens.failure = TokenError.unreachable('down');
    const completion = await bounded('the result', result);
    expect(completionOf(completion)).toEqual(
      endedBy(
        Interruption.attachUnauthenticated(TokenError.unreachable('down')),
        'UNAVAILABLE',
        'unknown',
      ),
    );
  });

  it('ends as its deadline where it has none left to re-attach with', async () => {
    const w = await world();
    const starting = w.client.start(call());
    const first = await accepting(w.peer, accepted({ deadlineMs: w.manual.wallMs() + 100 }));
    const handle = runningOf(await bounded('the start', starting));
    const result = handle.result();
    first.finish(14);
    await bounded('the backoff to be asleep', w.manual.untilAsleep(waits.reattachBackoff, 1));
    w.manual.advance(100);
    expect(completionOf(await bounded('the result', result))).toEqual(
      endedBy(Interruption.deadlinePassed(), 'DEADLINE_EXCEEDED', 'unknown'),
    );
    expect(w.peer.streamsReceived).toBe(1);
  });

  it('ends as its deadline where the re-attach does not finish before it', async () => {
    const w = await world();
    const starting = w.client.start(call());
    const first = await accepting(w.peer, accepted({ deadlineMs: w.manual.wallMs() + 5_000 }));
    const result = runningOf(await bounded('the start', starting)).result();
    first.finish(14);
    await afterWaiting(w.manual, waits.reattachBackoff, 100);
    await stream(w.peer);
    await bounded(
      'the deadline to be asleep',
      w.manual.untilDue(waits.reattachDeadline, [w.manual.now() + 4_900]),
    );
    w.manual.advance(4_900);
    expect(completionOf(await bounded('the result', result))).toEqual(
      endedBy(Interruption.deadlinePassed(), 'DEADLINE_EXCEEDED', 'unknown'),
    );
  });

  it('ends as a violation where it is the call accepted twice on its stream', async () => {
    const w = await world();
    const { handle, first } = await running(w);
    const result = handle.result();
    first.write(accepted());
    expect(completionOf(await bounded('the result', result))).toEqual(
      endedBy(Interruption.protocol(ProtocolViolation.acceptedTwice()), 'INTERNAL', 'unknown'),
    );
  });

  it('ends as a violation where a re-attach answers with another call', async () => {
    const w = await world();
    const { handle, first } = await running(w);
    const result = handle.result();
    first.finish(14);
    await afterWaiting(w.manual, waits.reattachBackoff, 100);
    await accepting(w.peer, accepted({ callId: OTHER_CALL }));
    expect(completionOf(await bounded('the result', result))).toEqual(
      endedBy(
        Interruption.protocol(ProtocolViolation.attachedAnotherCall(OTHER_CALL)),
        'INTERNAL',
        'unknown',
      ),
    );
  });

  it('ends as a violation where a branch comes on a stream that follows one result', async () => {
    const w = await world();
    const { handle, first } = await running(w);
    const result = handle.result();
    first.write(serverFrame({ frame: { case: 'branch', value: { group: 'g' } } }));
    expect(completionOf(await bounded('the result', result))).toEqual(
      endedBy(
        Interruption.protocol(ProtocolViolation.unexpectedFrame('a branch result')),
        'INTERNAL',
        'unknown',
      ),
    );
  });
});

describe('a call that is stopped waiting on or cancelled', () => {
  it('tells the gateway the caller detached, and leaves once the gateway closed the stream', async () => {
    const w = await world();
    const starting = w.client.start(call());
    const first = await accepting(w.peer);
    const handle = runningOf(await bounded('the start', starting));
    const detached = handle.detach();
    await bounded('the header', first.nextRequest());
    const frame = decodeOf(
      InvokeClientFrameSchema,
      await bounded('the detach', first.nextRequest()),
    );
    expect(frame.frame.case).toBe('detach');
    first.finish(0);
    await bounded('the detach', detached);
  });

  it('is cancelled by the id of the call, with the reason, and answers where the call stands', async () => {
    const w = await world();
    const starting = w.client.start(call());
    await accepting(w.peer);
    const handle = runningOf(await bounded('the start', starting));
    const cancelling = handle.cancel('no longer needed');
    const arrived = await stream(w.peer);
    expect(arrived.headers[':path']).toBe('/ostrel.gateway.v1.Gateway/Cancel');
    expect(
      decodeOf(CancelRequestSchema, await bounded('the request', arrived.nextRequest())),
    ).toEqual(
      create(CancelRequestSchema, {
        selector: { case: 'callId', value: CALL_ID },
        reason: 'no longer needed',
      }),
    );
    arrived.open();
    arrived.write(cancelledOf(CallState.RUNNING));
    arrived.finish(0);
    expect(await bounded('the cancel', cancelling)).toEqual({
      callId: CALL_ID,
      op: ID,
      state: 'RUNNING',
      cancelRequested: false,
      deadlineMs: undefined,
      completion: undefined,
    });
  });

  it('is cancelled with no reason where none is given', async () => {
    const w = await world();
    const cancelling = w.client.cancel(CALL_ID);
    const arrived = await stream(w.peer);
    expect(
      decodeOf(CancelRequestSchema, await bounded('the request', arrived.nextRequest())).reason,
    ).toBe('');
    arrived.open();
    arrived.write(cancelledOf(CallState.COMPLETED));
    arrived.finish(0);
    await bounded('the cancel', cancelling);
  });

  it('is cancelled by the key of the call, for the op', async () => {
    const w = await world();
    const cancelling = w.client.cancelByKey(ID, 'order-7', 'why');
    const arrived = await stream(w.peer);
    expect(
      decodeOf(CancelRequestSchema, await bounded('the request', arrived.nextRequest())),
    ).toEqual(
      create(CancelRequestSchema, {
        selector: { case: 'key', value: { op: ID, idempotencyKey: 'order-7' } },
        reason: 'why',
      }),
    );
    arrived.open();
    arrived.write(cancelledOf(CallState.QUEUED));
    arrived.finish(0);
    expect(await bounded('the cancel', cancelling)).toEqual({
      callId: CALL_ID,
      op: ID,
      state: 'QUEUED',
      cancelRequested: false,
      deadlineMs: undefined,
      completion: undefined,
    });
  });

  it.each([256, 1])('is cancelled with a reason of %s characters', async (length) => {
    const w = await world();
    const cancelling = w.client.cancel(CALL_ID, 'é'.repeat(length));
    const arrived = await stream(w.peer);
    arrived.open();
    arrived.write(cancelledOf(CallState.RUNNING));
    arrived.finish(0);
    await bounded('the cancel', cancelling);
  });

  it('is not cancelled with a reason of more than 256 characters, and nothing is sent', async () => {
    const w = await world();
    await expect(w.client.cancel(CALL_ID, 'é'.repeat(257))).rejects.toThrow(
      new RangeError('a cancel reason has 257 characters, more than 256'),
    );
    await expect(w.client.cancelByKey(ID, 'k', 'é'.repeat(257))).rejects.toThrow(RangeError);
    expect(w.peer.streamsReceived).toBe(0);
  });

  it('is read for where it stands, with its result where that is asked', async () => {
    const w = await world();
    const reading = w.client.callStatus(CALL_ID, true);
    const arrived = await stream(w.peer);
    expect(arrived.headers[':path']).toBe('/ostrel.gateway.v1.Gateway/GetCall');
    expect(
      decodeOf(GetCallRequestSchema, await bounded('the request', arrived.nextRequest())),
    ).toEqual(create(GetCallRequestSchema, { callId: CALL_ID, includeResult: true }));
    arrived.open();
    arrived.write(statusOf(CallState.COMPLETED));
    arrived.finish(0);
    expect(await bounded('the status', reading)).toEqual({
      callId: CALL_ID,
      op: ID,
      state: 'COMPLETED',
      cancelRequested: false,
      deadlineMs: undefined,
      completion: undefined,
    });
  });
});

describe('a call that is attached to', () => {
  it('is the handle of the call, asked of for the op it must be of', async () => {
    const w = await world();
    const attaching = w.client.attach(CALL_ID, { expectedOp: ID, timeoutMs: 20_000 });
    const arrived = await stream(w.peer);
    const frame = decodeOf(
      AttachClientFrameSchema,
      await bounded('the header', arrived.nextRequest()),
    );
    expect(frame.frame).toEqual({
      case: 'header',
      value: create(AttachHeaderSchema, {
        callId: CALL_ID,
        expectedOp: ID,
        timeout: { seconds: 20n, nanos: 0 },
      }),
    });
    arrived.open();
    arrived.write(accepted({ attached: true }));
    expect(attachedOf(await bounded('the attach', attaching))).toMatchObject({
      callId: CALL_ID,
      attached: true,
    });
  });

  it('asks the call for its own timeout where none is named, and for any op', async () => {
    const w = await world();
    const attaching = w.client.attach(CALL_ID, {});
    const arrived = await stream(w.peer);
    const frame = decodeOf(
      AttachClientFrameSchema,
      await bounded('the header', arrived.nextRequest()),
    );
    expect(frame.frame).toEqual({
      case: 'header',
      value: create(AttachHeaderSchema, { callId: CALL_ID, expectedOp: '' }),
    });
    arrived.open();
    arrived.write(accepted());
    await bounded('the attach', attaching);
  });

  it('is how the call ended where it had ended, with no accepted frame', async () => {
    const w = await world();
    const attaching = w.client.attach(CALL_ID, {});
    const arrived = await stream(w.peer);
    arrived.open();
    arrived.write(completed(Uint8Array.from([5])));
    expect(await bounded('the attach', attaching)).toEqual({
      ok: true,
      value: {
        running: false,
        completion: { kind: 'response', payload: Buffer.from([5]), executed: 'yes' },
      },
    });
  });

  it('is a violation where the gateway answers with another call', async () => {
    const w = await world();
    const attaching = w.client.attach(CALL_ID, {});
    await accepting(w.peer, accepted({ callId: OTHER_CALL }));
    expect(failureOf(await bounded('the attach', attaching))).toEqual(
      endedBy(
        Interruption.protocol(ProtocolViolation.attachedAnotherCall(OTHER_CALL)),
        'INTERNAL',
        'unknown',
      ),
    );
  });

  it.each([
    ['progress', progress(10, 'x'), ProtocolViolation.beforeAccepted('progress')],
    [
      'a branch',
      serverFrame({ frame: { case: 'branch', value: { group: 'g' } } }),
      ProtocolViolation.beforeAccepted('a branch result'),
    ],
  ])(
    'is a violation where %s comes before the attach is accepted',
    async (_what, frame, violation) => {
      const w = await world();
      const attaching = w.client.attach(CALL_ID, {});
      await accepting(w.peer, frame);
      expect(failureOf(await bounded('the attach', attaching))).toEqual(
        endedBy(Interruption.protocol(violation), 'INTERNAL', 'unknown'),
      );
    },
  );

  it('is a failure of the attach where its stream closes before any frame', async () => {
    const w = await world();
    const attaching = w.client.attach(CALL_ID, {});
    const arrived = await stream(w.peer);
    arrived.open();
    arrived.finish(0);
    expect(await bounded('the attach', attaching)).toEqual({
      ok: false,
      failure: endedBy(
        Interruption.beforeAccepted(StreamBroken.closed()),
        'UNAVAILABLE',
        'unknown',
      ),
    });
  });

  it('is refused with the status of the gateway, unknown to have run', async () => {
    const w = await world();
    const attaching = w.client.attach(CALL_ID, {});
    (await stream(w.peer)).trailersOnly(5, 'no such call');
    expect(failureOf(await bounded('the attach', attaching))).toEqual(
      endedBy(
        Interruption.beforeAccepted(StreamBroken.rpc('NOT_FOUND', 'no such call')),
        'UNAVAILABLE',
        'unknown',
      ),
    );
  });

  it('is refused as rejected where the client has no token', async () => {
    const w = await world();
    w.tokens.failure = TokenError.unreachable('down');
    expect(failureOf(await bounded('the attach', w.client.attach(CALL_ID, {})))).toEqual(
      endedBy(
        Interruption.attachUnauthenticated(TokenError.unreachable('down')),
        'UNAVAILABLE',
        'unknown',
      ),
    );
  });

  it('is given up on after the bound of an attempt, as a call no node answered', async () => {
    const w = await world();
    const attaching = w.client.attach(CALL_ID, {});
    await stream(w.peer);
    await bounded('the attempt to be asleep', w.manual.untilDue(waits.rpcAttempt, [10_000]));
    w.manual.advance(10_000);
    expect(failureOf(await bounded('the attach', attaching))).toEqual(
      endedBy(Interruption.beforeAccepted(StreamBroken.noNodeAnswered()), 'UNAVAILABLE', 'unknown'),
    );
  });
});

/** What Cancel answers: the status of the call, one level down in a CancelResponse. */
function cancelledOf(state: CallState): Uint8Array {
  return encodeOf(CancelResponseSchema, { status: { callId: CALL_ID, op: ID, state } });
}

function statusOf(state: CallState): Uint8Array {
  return encodeOf(CallStatusSchema, { callId: CALL_ID, op: ID, state });
}

describe('what ends a call stream the caller follows', () => {
  it('is a stream that carries a message that is no frame, which ends the start as a break', async () => {
    const { client, peer } = await world();
    const starting = client.start(call());
    const arrived = await stream(peer);
    arrived.open();
    arrived.write(Uint8Array.from([0xff, 0xff, 0xff]));
    const failure = failureOf(await bounded('the start', starting));
    expect(failure).toEqual({
      ...endedBy(
        Interruption.beforeAccepted(StreamBroken.rpc('INTERNAL', '')),
        'UNAVAILABLE',
        'unknown',
      ),
      detail: expect.any(String) as string,
      interruption: expect.any(Interruption) as Interruption,
    });
    expect(breakOf(failure)).toEqual({ kind: 'rpc', code: 'INTERNAL' });
  });

  it('is a stream that carries a message that is no frame, which ends the wait as a break to attach again from', async () => {
    const w = await world();
    const starting = w.client.start(call());
    const first = await accepting(w.peer);
    const result = runningOf(await bounded('the start', starting)).result();
    first.write(Uint8Array.from([0xff, 0xff, 0xff]));
    await afterWaiting(w.manual, waits.reattachBackoff, 100);
    const second = await accepting(w.peer);
    second.write(completed(Uint8Array.from([5])));
    expect(await bounded('the result', result)).toEqual({
      kind: 'response',
      payload: Buffer.from([5]),
      executed: 'yes',
    });
  });

  it('is a stream the keyed submission gave up on because the window closed while it opened, ending as the deadline where no break came before', async () => {
    const { client, peer, manual } = await world();
    const starting = client.start(keyed());
    await stream(peer);
    await bounded('the deadline to be asleep', manual.untilAsleep(waits.rpcAttempt, 1));
    manual.advance(10_000);
    await afterWaiting(manual, waits.resubmissionBackoff, 100);
    await stream(peer);
    await bounded('the window to be asleep', manual.untilDue(waits.resubmissionWindow, [60_000]));
    manual.advance(60_000);
    expect(failureOf(await bounded('the start', starting))).toEqual(
      endedBy(Interruption.beforeAccepted(StreamBroken.noNodeAnswered()), 'UNAVAILABLE', 'unknown'),
    );
  });
});

describe('a call whose time is gone before anything is sent', () => {
  it('ends as its deadline, nothing run, where its timeout is less than a microsecond', async () => {
    const { client, peer } = await world();
    expect(
      failureOf(await bounded('the start', client.start(keyed({ timeoutMs: 0.0005 })))),
    ).toEqual(endedBy(Interruption.deadlinePassed(), 'DEADLINE_EXCEEDED', 'unknown'));
    expect(peer.streamsReceived).toBe(0);
  });

  it('ends as its deadline, with no attach made, where the deadline it was accepted with had passed when its stream broke', async () => {
    const w = await world();
    const starting = w.client.start(call());
    const first = await accepting(w.peer, accepted({ deadlineMs: w.manual.wallMs() }));
    const result = runningOf(await bounded('the start', starting)).result();
    first.finish(14);
    expect(completionOf(await bounded('the result', result))).toEqual(
      endedBy(Interruption.deadlinePassed(), 'DEADLINE_EXCEEDED', 'unknown'),
    );
    expect(w.peer.streamsReceived).toBe(1);
  });
});

describe('what ends a re-attach', () => {
  it('is, for a gateway that broke the call protocol, that violation', () => {
    expect(retryOf(RpcFailed.violated(ProtocolViolation.emptyFrame()))).toEqual({
      again: false,
      interruption: Interruption.protocol(ProtocolViolation.emptyFrame()),
    });
  });
});

describe('a client that follows the streams of a call', () => {
  it('lists the streams capability on the attach, and on the attach again of the call it joined', async () => {
    const rigged = await rig();
    const client = new Client(rigged.gateway).following('streams');
    const attaching = client.attach(CALL_ID, {});
    const first = await stream(rigged.peer);
    expect(first.headers['ostrel-capabilities']).toBe(STREAM_CAPABILITIES);
    first.open();
    first.write(accepted());
    const attached = await bounded('the attach', attaching);
    if (!attached.ok || !attached.value.running) {
      throw new Error('the call was running');
    }
    const result = attached.value.handle.result();

    first.finish(14, 'draining');
    await afterWaiting(rigged.manual, waits.reattachBackoff, 100);
    const second = await stream(rigged.peer);

    expect(second.headers['ostrel-capabilities']).toBe(STREAM_CAPABILITIES);
    second.open();
    second.write(accepted({ attached: true }));
    second.write(completed(Uint8Array.from([5])));
    expect(await bounded('the result', result)).toEqual({
      kind: 'response',
      payload: Buffer.from([5]),
      executed: 'yes',
    });
  });
});
