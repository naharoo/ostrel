import { create } from '@bufbuild/protobuf';
import { DurationSchema } from '@bufbuild/protobuf/wkt';
import { describe, expect, it } from 'vitest';
import { Executed as WireExecuted } from './wire/gen/ostrel/gateway/v1/gateway_pb.js';

import { OstrelCallError, ProtocolViolation } from './outcome.js';
import type { Result } from './result.js';
import { waits } from './time.js';
import type { CallOptions } from './ops.js';
import { bounded } from './testing/bounded.js';
import { CALL_ID, accepted, decodeOf, ended, progress, serverFrame } from './testing/frames.js';
import { ostrelFailure, refusedFor, thrownFailure } from './testing/failures.js';
import { cleanAfterEach } from './testing/gateway-rig.js';
import {
  branchFrame,
  refusal,
  decisionFrame,
  itemMessage,
  responseBytes,
} from './testing/stream-frames.js';
import {
  ANNOUNCE,
  announceOp,
  answeringCancel,
  drain,
  serving,
  streamWorld,
} from './testing/stream-world.js';
import {
  AttachClientFrameSchema,
  AttachHeaderSchema,
  CallStatusSchema,
  CancelRequestSchema,
  Executed,
  InvokeClientFrameSchema,
  OutcomeCode,
} from './wire/gen/ostrel/gateway/v1/gateway_pb.js';

cleanAfterEach();

const request = itemMessage('announcement');
const BROADCAST_CAPABILITIES = 'attach,broadcast,cancel_by_key,moved,progress';

const status = (callId: string) => create(CallStatusSchema, { callId });

function valueOf(result: { readonly ok: boolean }): unknown {
  return (result as { value?: { callId: string } }).value?.callId;
}

describe('a broadcast that is started', () => {
  it('lists the capabilities of a caller that follows the branches, and answers once accepted', async () => {
    const w = await streamWorld();
    const starting = w.ostrel.branches(announceOp, request, { timeoutMs: 4_000 });

    const served = await serving(w.peer, accepted());
    const branches = await bounded('the branches', starting);

    expect(served.stream.headers['ostrel-capabilities']).toBe(BROADCAST_CAPABILITIES);
    expect(served.header).toMatchObject({ op: ANNOUNCE });
    expect(served.header.timeout).toEqual(create(DurationSchema, { seconds: 4n }));
    expect(branches.callId).toBe(CALL_ID);
  });
});

/** The kind of protocol violation a broadcast ended with, as the public failure of its outcome names it. */
function violationOf(collected: {
  readonly outcome: Result<unknown, unknown>;
}): string | undefined {
  const { outcome } = collected;
  if (outcome.ok || outcome.failure.kind !== 'ostrel') {
    throw new Error('the broadcast was to end in a failure of Ostrel');
  }
  const { interruption } = outcome.failure;
  return interruption?.kind === 'protocol' ? interruption.cause?.kind : undefined;
}

describe('the branches of a broadcast', () => {
  it('are yielded as each ends, and the decision that lists them ends the stream', async () => {
    const w = await streamWorld();
    const starting = w.ostrel.branches(announceOp, request);
    const { stream: node } = await serving(w.peer, accepted());
    const branches = await bounded('the branches', starting);

    node.write(branchFrame('east', responseBytes('e')));
    node.write(branchFrame('west', responseBytes('w'), OutcomeCode.RESPONDER_FAILED));
    node.write(
      decisionFrame(OutcomeCode.OK, responseBytes('chosen'), [
        { group: 'east', payload: responseBytes('e') },
        { group: 'west', payload: responseBytes('w'), code: OutcomeCode.RESPONDER_FAILED },
      ]),
    );

    const yielded = await bounded('the branches', drain(branches));
    expect(yielded).toHaveLength(2);
    expect(yielded[0]).toEqual({ responder: 'east', ok: true, value: status('e') });
    expect(yielded[1]).toEqual({
      responder: 'west',
      ok: false,
      failure: ostrelFailure({ code: 'RESPONDER_FAILED', executed: 'yes' }),
    });
  });

  it('include the ones only the decision lists, yielded after it is read', async () => {
    const w = await streamWorld();
    const starting = w.ostrel.branches(announceOp, request);
    const { stream: node } = await serving(w.peer, accepted());
    const branches = await bounded('the branches', starting);

    node.write(branchFrame('east', responseBytes('e')));
    node.write(
      decisionFrame(OutcomeCode.OK, responseBytes('chosen'), [
        { group: 'east', payload: responseBytes('e') },
        { group: 'west', payload: responseBytes('w') },
      ]),
    );

    const yielded = await bounded('the branches', drain(branches));
    expect(yielded.map((branch) => branch.responder)).toEqual(['east', 'west']);
    const collected = await bounded('the collect', branches.collect());
    expect(collected.branches.map((branch) => branch.responder)).toEqual(['east', 'west']);
    expect(collected.decided).toBe(true);
  });

  it('are kept where the consumer stops reading, and collect waits for the decision', async () => {
    const w = await streamWorld();
    const starting = w.ostrel.branches(announceOp, request);
    const { stream: node } = await serving(w.peer, accepted());
    const branches = await bounded('the branches', starting);
    node.write(branchFrame('east', responseBytes('e')));

    for await (const branch of branches) {
      expect(branch.responder).toBe('east');
      break;
    }
    node.write(
      decisionFrame(OutcomeCode.OK, responseBytes('chosen'), [
        { group: 'east', payload: responseBytes('e') },
      ]),
    );

    const collected = await bounded('the collect', branches.collect());
    expect(collected).toEqual({
      callId: CALL_ID,
      branches: [{ responder: 'east', ok: true, value: status('e') }],
      decided: true,
      outcome: { ok: true, value: status('chosen') },
    });
  });

  it('end the call in a protocol violation, keeping what was received, where a branch differs from the decision', async () => {
    const w = await streamWorld();
    const starting = w.ostrel.branches(announceOp, request);
    const { stream: node } = await serving(w.peer, accepted());
    const branches = await bounded('the branches', starting);

    node.write(branchFrame('east', responseBytes('e')));
    node.write(
      decisionFrame(OutcomeCode.OK, responseBytes('chosen'), [
        { group: 'east', payload: responseBytes('other') },
      ]),
    );

    const collected = await bounded('the collect', branches.collect());
    expect(collected.decided).toBe(false);
    expect(violationOf(collected)).toBe('branch_differs_from_final');
    expect(collected.branches.map((branch) => branch.responder)).toEqual(['east']);
    expect(collected.outcome).toEqual({
      ok: false,
      failure: ostrelFailure({
        code: 'INTERNAL',
        executed: 'unknown',
        detail:
          'the gateway broke the call protocol: the branch of `east` was sent as another outcome than the decision of the call lists',
        interruption: { kind: 'protocol', cause: { kind: 'branch_differs_from_final' } },
      }),
    });
  });

  it('end the call in a protocol violation where a branch comes twice on one stream', async () => {
    const w = await streamWorld();
    const starting = w.ostrel.branches(announceOp, request);
    const { stream: node } = await serving(w.peer, accepted());
    const branches = await bounded('the branches', starting);

    node.write(branchFrame('east', responseBytes('e')));
    node.write(branchFrame('east', responseBytes('e')));

    const collected = await bounded('the collect', branches.collect());
    expect(collected.decided).toBe(false);
    expect(violationOf(collected)).toBe('branch_repeated');
    expect(collected.outcome).toEqual({
      ok: false,
      failure: ostrelFailure({
        code: 'INTERNAL',
        executed: 'unknown',
        detail:
          'the gateway broke the call protocol: the branch of `east` came twice on one stream',
        interruption: { kind: 'protocol', cause: { kind: 'branch_repeated' } },
      }),
    });
    expect(collected.branches).toHaveLength(1);
  });

  it('are yielded once where a re-attached stream sends them again', async () => {
    const w = await streamWorld();
    const starting = w.ostrel.branches(announceOp, request);
    const { stream: node } = await serving(w.peer, accepted());
    const branches = await bounded('the branches', starting);
    node.write(branchFrame('east', responseBytes('e')));
    const iterator = branches[Symbol.asyncIterator]();
    expect((await bounded('the first', iterator.next())).value).toEqual({
      responder: 'east',
      ok: true,
      value: status('e'),
    });

    node.finish(0);
    const second = iterator.next();
    await bounded(
      'the sdk to wait to attach again',
      w.manual.untilAsleep(waits.reattachBackoff, 1),
    );
    w.manual.advance(60_000);
    const attach = await bounded('the attach', w.peer.nextStream());
    expect(attach.headers[':path']).toBe('/ostrel.gateway.v1.Gateway/Attach');
    expect(attach.headers['ostrel-capabilities']).toBe(BROADCAST_CAPABILITIES);
    const header = decodeOf(AttachClientFrameSchema, await attach.nextRequest()).frame;
    if (header.case !== 'header') {
      throw new Error('the first message of an attach was to be its header');
    }
    expect(header.value.callId).toBe(CALL_ID);
    attach.open();
    attach.write(accepted());
    attach.write(branchFrame('east', responseBytes('e')));
    attach.write(branchFrame('west', responseBytes('w')));
    attach.write(
      decisionFrame(OutcomeCode.OK, responseBytes('chosen'), [
        { group: 'east', payload: responseBytes('e') },
        { group: 'west', payload: responseBytes('w') },
      ]),
    );

    expect((await bounded('the second', second)).value).toEqual({
      responder: 'west',
      ok: true,
      value: status('w'),
    });
    expect((await bounded('the end', iterator.next())).done).toBe(true);
    expect((await bounded('the collect', branches.collect())).branches).toHaveLength(2);
  });

  it('are kept where the call cannot be followed any further, and the call is not decided', async () => {
    const w = await streamWorld();
    const starting = w.ostrel.branches(announceOp, request);
    const { stream: node } = await serving(w.peer, accepted());
    const branches = await bounded('the branches', starting);
    node.write(branchFrame('east', responseBytes('e')));
    node.finish(0);
    const collecting = branches.collect();
    await bounded(
      'the sdk to wait to attach again',
      w.manual.untilAsleep(waits.reattachBackoff, 1),
    );
    w.manual.advance(60_000);
    const attach = await bounded('the attach', w.peer.nextStream());
    attach.trailersOnly(7, 'not yours');

    const collected = await bounded('the collect', collecting);

    expect(collected.decided).toBe(false);
    expect(collected.branches.map((branch) => branch.responder)).toEqual(['east']);
    expect(collected.outcome).toEqual({
      ok: false,
      failure: ostrelFailure({
        code: 'UNAVAILABLE',
        executed: 'unknown',
        detail:
          "the sdk could not re-attach to the accepted call: the gateway ended the call's stream PERMISSION_DENIED: not yours",
        interruption: { kind: 'reattach', cause: { kind: 'rpc', code: 'PERMISSION_DENIED' } },
      }),
    });
  });
});

describe('a broadcast that is collected', () => {
  it('answers the response the collect rule chose, every branch of the decision, and that the call was decided', async () => {
    const w = await streamWorld();
    const collecting = w.ostrel.collect(announceOp, request);
    const { stream: node } = await serving(w.peer, accepted());

    node.write(progress(10, 'half'));
    node.write(
      decisionFrame(OutcomeCode.OK, responseBytes('chosen'), [
        { group: 'east', payload: responseBytes('e') },
        { group: 'west', payload: responseBytes('w') },
      ]),
    );

    const collected = await bounded('the collect', collecting);
    expect(collected.callId).toBe(CALL_ID);
    expect(collected.decided).toBe(true);
    expect(valueOf(collected.outcome)).toBe('chosen');
    expect(collected.branches.map((branch) => branch.responder)).toEqual(['east', 'west']);
  });

  it('hands the progress of the call to the observer while it waits', async () => {
    const w = await streamWorld();
    const reports: (number | undefined)[] = [];
    const collecting = w.ostrel.collect(announceOp, request, {
      onProgress: (report) => reports.push(report.percent),
    });
    const { stream: node } = await serving(w.peer, accepted());

    node.write(progress(40, 'forty'));
    node.write(decisionFrame(OutcomeCode.OK, responseBytes('c'), []));
    await bounded('the collect', collecting);

    expect(reports).toEqual([40]);
  });

  it('is decided where the decision is a failure, which is the outcome, with the branches it lists', async () => {
    const w = await streamWorld();
    const collecting = w.ostrel.collect(announceOp, request);
    const { stream: node } = await serving(w.peer, accepted());

    node.write(
      decisionFrame(OutcomeCode.RESPONDER_FAILED, new Uint8Array(), [
        { group: 'east', payload: new Uint8Array(), code: OutcomeCode.RESPONDER_FAILED },
      ]),
    );

    const collected = await bounded('the collect', collecting);
    expect(collected.decided).toBe(true);
    expect(collected).toEqual({
      callId: CALL_ID,
      branches: [
        {
          responder: 'east',
          ok: false,
          failure: ostrelFailure({ code: 'RESPONDER_FAILED', executed: 'yes' }),
        },
      ],
      decided: true,
      outcome: { ok: false, failure: ostrelFailure({ code: 'RESPONDER_FAILED', executed: 'yes' }) },
    });
  });

  it('answers how the call failed, with no id and no branch, where it was never accepted', async () => {
    const w = await streamWorld();
    const collecting = w.ostrel.collect(announceOp, request);
    const node = await bounded('the stream', w.peer.nextStream());
    node.open();
    node.write(ended(OutcomeCode.REJECTED, { executed: WireExecuted.NO }));

    const collected = await bounded('the collect', collecting);

    expect(collected).toEqual({
      callId: undefined,
      branches: [],
      decided: false,
      outcome: {
        ok: false,
        failure: ostrelFailure({ code: 'REJECTED', executed: 'no' }),
      },
    });
  });

  it('throws where the caller asked for errors to be thrown and the call failed', async () => {
    const w = await streamWorld();
    const collecting = w.ostrel.collect(announceOp, request, { throwOnError: true });
    const node = await bounded('the stream', w.peer.nextStream());
    node.trailersOnly(14, 'draining');

    await expect(bounded('the collect', collecting)).rejects.toBeInstanceOf(OstrelCallError);
  });

  it('is proven never written as a request-response call is: no connection twice leaves the execution NO', async () => {
    const w = await streamWorld();
    w.failDials(2);

    const collected = await bounded('the collect', w.ostrel.collect(announceOp, request));

    expect(collected.outcome).toEqual({
      ok: false,
      failure: ostrelFailure({
        code: 'UNAVAILABLE',
        executed: 'no',
        detail:
          'the call could not be sent to a node: no sending of the call reached a node: the node could not be reached',
        interruption: { kind: 'before_accepted', cause: { kind: 'never_written' } },
      }),
    });
  });
});

describe('a broadcast that is not accepted', () => {
  it('rejects the branches with the failure of the call', async () => {
    const w = await streamWorld();
    const starting = w.ostrel.branches(announceOp, request);
    const node = await bounded('the stream', w.peer.nextStream());
    node.trailersOnly(14, 'draining');

    expect(await thrownFailure(bounded('the branches', starting))).toEqual(
      ostrelFailure({
        code: 'UNAVAILABLE',
        executed: 'unknown',
        detail:
          "the call's stream broke before Ostrel accepted the call, which may have admitted it already: the gateway ended the call's stream UNAVAILABLE: draining",
        interruption: { kind: 'before_accepted', cause: { kind: 'rpc', code: 'UNAVAILABLE' } },
      }),
    );
  });

  it('is accepted even where the headers, the accepted frame and a failing status come in one write', async () => {
    const w = await streamWorld();
    const starting = w.ostrel.branches(announceOp, request);
    const node = await bounded('the stream', w.peer.nextStream());

    node.answerAtOnce([accepted()], 14, 'draining');

    const branches = await bounded('the branches', starting);
    expect(branches.callId).toBe(CALL_ID);
  });
});

describe('a broadcast that is cancelled', () => {
  it('asks Ostrel to stop the call by its id with the reason', async () => {
    const w = await streamWorld();
    const starting = w.ostrel.branches(announceOp, request);
    await serving(w.peer, accepted());
    const branches = await bounded('the branches', starting);

    const cancelling = branches.cancel('enough');
    const asked = await answeringCancel(w.peer, ANNOUNCE);
    await bounded('the cancel', cancelling);

    expect(asked).toEqual(
      create(CancelRequestSchema, {
        selector: { case: 'callId', value: CALL_ID },
        reason: 'enough',
      }),
    );
  });
});

describe('the options of a broadcast', () => {
  it.each<readonly [string, CallOptions, string]>([
    [
      'a timeout of no time',
      { timeoutMs: 0 },
      refusal(
        'the timeout of the call is not valid: a call timeout must be longer than no time at all',
      ),
    ],
    [
      'a target group, for no group is chosen',
      { targetGroup: 'g' },
      refusal(
        `a target group cannot be named: the op \`${ANNOUNCE}\` does not dispatch to a named group`,
      ),
    ],
    [
      'a metadata name that cannot be sent',
      { metadata: { 'Bad Name': 'v' } },
      refusal('the metadata name of the call is not valid: a metadata name must be lowercase'),
    ],
  ])('refuse %s as INVALID_ARGUMENT with nothing written', async (_what, options, detail) => {
    const w = await streamWorld();

    const collected = await bounded('the collect', w.ostrel.collect(announceOp, request, options));

    expect(collected.outcome).toEqual({
      ok: false,
      failure: ostrelFailure({
        code: 'REJECTED',
        rejectReason: 'INVALID_ARGUMENT',
        executed: 'no',
        detail,
        interruption: { kind: 'invalid_request', cause: undefined },
      }),
    });
    expect(w.peer.streamsReceived).toBe(0);
    expect(await thrownFailure(w.ostrel.branches(announceOp, request, options))).toEqual(
      ostrelFailure({
        code: 'REJECTED',
        rejectReason: 'INVALID_ARGUMENT',
        executed: 'no',
        detail,
        interruption: { kind: 'invalid_request', cause: undefined },
      }),
    );
  });
});

describe('the violations of a broadcast', () => {
  async function accepting() {
    const w = await streamWorld();
    const starting = w.ostrel.branches(announceOp, request);
    const { stream: node } = await serving(w.peer, accepted());
    const branches = await bounded('the branches', starting);
    return { w, node, branches };
  }

  it('end the call, keeping what was received, where a re-attached stream sends a branch again with another outcome', async () => {
    const { w, node, branches } = await accepting();
    node.write(branchFrame('east', responseBytes('e')));
    const iterator = branches[Symbol.asyncIterator]();
    await bounded('the first', iterator.next());
    node.finish(0);
    const collecting = branches.collect();
    await bounded('the wait to attach', w.manual.untilAsleep(waits.reattachBackoff, 1));
    w.manual.advance(60_000);
    const attach = await bounded('the attach', w.peer.nextStream());
    attach.open();
    attach.write(accepted());
    attach.write(branchFrame('east', responseBytes('other')));

    const collected = await bounded('the collect', collecting);

    expect(violationOf(collected)).toBe('branch_changed');
    expect(collected.decided).toBe(false);
    expect(collected.branches.map((branch) => branch.responder)).toEqual(['east']);
  });

  it('end the call where a branch carries no outcome', async () => {
    const { node, branches } = await accepting();
    node.write(
      serverFrame({
        frame: { case: 'branch', value: { group: 'east', payload: responseBytes('e') } },
      }),
    );

    const collected = await bounded('the collect', branches.collect());

    expect(violationOf(collected)).toBe('branch_without_outcome');
    expect(collected.decided).toBe(false);
    expect(collected.branches).toEqual([]);
  });

  it('end the call, keeping what was received, where the decision does not list a branch that was sent', async () => {
    const { node, branches } = await accepting();
    node.write(branchFrame('east', responseBytes('e')));
    node.write(
      decisionFrame(OutcomeCode.OK, responseBytes('chosen'), [
        { group: 'west', payload: responseBytes('w') },
      ]),
    );

    const collected = await bounded('the collect', branches.collect());

    expect(violationOf(collected)).toBe('branch_not_in_final');
    expect(collected.decided).toBe(false);
    expect(collected.branches.map((branch) => branch.responder)).toEqual(['east']);
  });

  it('end the call where the decision lists a branch that carries no outcome', async () => {
    const { node, branches } = await accepting();
    node.write(
      serverFrame({
        frame: {
          case: 'final',
          value: {
            outcome: { code: OutcomeCode.OK, executed: Executed.YES },
            payload: responseBytes('chosen'),
            branches: [{ group: 'west', payload: responseBytes('w') }],
          },
        },
      }),
    );

    const collected = await bounded('the collect', branches.collect());

    expect(violationOf(collected)).toBe('branch_without_outcome');
    expect(collected.decided).toBe(false);
  });
});

describe('a broadcast that is followed to its decision', () => {
  it('throws, where the caller asked for errors to be thrown, the failure the decision is', async () => {
    const w = await streamWorld();
    const collecting = w.ostrel.collect(announceOp, request, { throwOnError: true });
    const { stream: node } = await serving(w.peer, accepted());
    node.write(decisionFrame(OutcomeCode.RESPONDER_FAILED, new Uint8Array(), []));

    expect(await thrownFailure(bounded('the collect', collecting))).toEqual(
      ostrelFailure({ code: 'RESPONDER_FAILED', executed: 'yes' }),
    );
  });

  it('can be detached from, which tells the gateway this caller stops waiting', async () => {
    const w = await streamWorld();
    const starting = w.ostrel.branches(announceOp, request);
    const { stream: node } = await serving(w.peer, accepted());
    const branches = await bounded('the branches', starting);

    const detached = branches.detach();

    expect(
      decodeOf(InvokeClientFrameSchema, await bounded('the detach', node.nextRequest())).frame.case,
    ).toBe('detach');
    node.finish(0);
    await bounded('the detach', detached);
  });
});

describe('a broadcast that is attached to', () => {
  async function attaching(options?: CallOptions) {
    const w = await streamWorld();
    const attaching = w.ostrel.attachBranches(announceOp, CALL_ID, options);
    const attach = await bounded('the attach', w.peer.nextStream());
    return { w, attaching, attach };
  }

  it('lists the broadcast capability and names the op it expects, then joins the running call and collects the branches it carries', async () => {
    const { attaching: pending, attach } = await attaching({ timeoutMs: 3_000 });
    expect(attach.headers[':path']).toBe('/ostrel.gateway.v1.Gateway/Attach');
    expect(attach.headers['ostrel-capabilities']).toBe(BROADCAST_CAPABILITIES);
    const header = decodeOf(AttachClientFrameSchema, await attach.nextRequest()).frame;
    expect(header).toEqual({
      case: 'header',
      value: create(AttachHeaderSchema, {
        callId: CALL_ID,
        expectedOp: ANNOUNCE,
        timeout: { seconds: 3n, nanos: 0 },
      }),
    });
    attach.open();
    attach.write(accepted());

    const attached = await bounded('the attach answer', pending);

    if (!attached.running) {
      throw new Error('the broadcast was running');
    }
    expect(attached.branches.callId).toBe(CALL_ID);
    attach.write(branchFrame('east', responseBytes('e')));
    attach.write(
      decisionFrame(OutcomeCode.OK, responseBytes('chosen'), [
        { group: 'east', payload: responseBytes('e') },
      ]),
    );
    const collected = await bounded('the collect', attached.branches.collect());
    expect(collected.decided).toBe(true);
    expect(collected.branches.map((branch) => branch.responder)).toEqual(['east']);
  });

  async function attachedWith(frames: readonly Uint8Array[]) {
    const { attaching: pending, attach } = await attaching();
    attach.open();
    for (const frame of frames) {
      attach.write(frame);
    }
    return pending;
  }

  it('answers every branch the decision lists where the call had ended already, as Rust answers a broadcast that ended', async () => {
    const attached = await bounded(
      'the attach answer',
      attachedWith([
        decisionFrame(OutcomeCode.OK, responseBytes('chosen'), [
          { group: 'east', payload: responseBytes('e') },
          { group: 'west', payload: responseBytes('w'), code: OutcomeCode.RESPONDER_FAILED },
        ]),
      ]),
    );

    if (attached.running) {
      throw new Error('the broadcast had ended');
    }
    expect(attached.collected.decided).toBe(true);
    expect(attached.collected.outcome).toEqual({ ok: true, value: status('chosen') });
    expect(attached.collected.branches.map((branch) => [branch.responder, branch.ok])).toEqual([
      ['east', true],
      ['west', false],
    ]);
  });

  it('answers the branches sent before the decision where the call had ended already and the decision lists none', async () => {
    const attached = await bounded(
      'the attach answer',
      attachedWith([
        branchFrame('east', responseBytes('e')),
        branchFrame('west', responseBytes('w')),
        decisionFrame(OutcomeCode.OK, responseBytes('chosen'), []),
      ]),
    );

    if (attached.running) {
      throw new Error('the broadcast had ended');
    }
    expect(attached.collected.branches.map((branch) => branch.responder)).toEqual(['east', 'west']);
    expect(attached.collected.decided).toBe(true);
  });

  it('answers the decision alone where it was sent with no branch and lists none', async () => {
    const attached = await bounded(
      'the attach answer',
      attachedWith([decisionFrame(OutcomeCode.OK, responseBytes('chosen'), [])]),
    );

    expect(attached).toEqual({
      running: false,
      collected: {
        callId: CALL_ID,
        decided: true,
        branches: [],
        outcome: { ok: true, value: status('chosen') },
      },
    });
  });

  it.each([
    [
      'a branch the decision does not list',
      [
        branchFrame('east', responseBytes('e')),
        decisionFrame(OutcomeCode.OK, responseBytes('c'), [
          { group: 'west', payload: responseBytes('w') },
        ]),
      ],
      'branch_not_in_final',
      ProtocolViolation.branchNotInFinal('east'),
    ],
    [
      'a branch the decision lists as another',
      [
        branchFrame('east', responseBytes('e')),
        decisionFrame(OutcomeCode.OK, responseBytes('c'), [
          { group: 'east', payload: responseBytes('other') },
        ]),
      ],
      'branch_differs_from_final',
      ProtocolViolation.branchDiffersFromFinal('east'),
    ],
    [
      'a branch that comes twice',
      [branchFrame('east', responseBytes('e')), branchFrame('east', responseBytes('e'))],
      'branch_repeated',
      ProtocolViolation.branchRepeated('east'),
    ],
    [
      'an accepted frame of another call',
      [accepted({ callId: 'c_01890a5d-ac96-774b-bcce-b302099a8058' })],
      'attached_another_call',
      ProtocolViolation.attachedAnotherCall('c_01890a5d-ac96-774b-bcce-b302099a8058'),
    ],
    [
      'a progress report before the call is accepted',
      [progress(10, 'a')],
      'before_accepted',
      ProtocolViolation.beforeAccepted('progress'),
    ],
    [
      'an accepted frame after a branch',
      [branchFrame('east', responseBytes('e')), accepted()],
      'accepted_after_branch',
      ProtocolViolation.acceptedAfterBranch(),
    ],
  ])(
    'is refused for %s, as the gateway breaking the protocol',
    async (_what, frames, kind, violation) => {
      const failure = await attachedWith(frames).then(
        () => undefined,
        (error: unknown) => (error as { failure: unknown }).failure,
      );

      expect(failure).toEqual(
        ostrelFailure({
          code: 'INTERNAL',
          executed: 'unknown',
          detail: `the gateway broke the call protocol: ${violation.message}`,
          interruption: { kind: 'protocol', cause: { kind } },
        }),
      );
    },
  );

  it('rejects as interrupted before it was accepted where its stream ends with no frame', async () => {
    const { attaching: pending, attach } = await attaching();
    attach.open();
    attach.finish(14, 'gone');

    expect(await thrownFailure(bounded('the attach answer', pending))).toEqual(
      ostrelFailure({
        code: 'UNAVAILABLE',
        executed: 'unknown',
        detail:
          "the call's stream broke before Ostrel accepted the call, which may have admitted it already: the gateway ended the call's stream UNAVAILABLE: gone",
        interruption: { kind: 'before_accepted', cause: { kind: 'rpc', code: 'UNAVAILABLE' } },
      }),
    );
  });

  it('rejects with the failure the call ended with where it ended as one and sent no branch', async () => {
    expect(
      await thrownFailure(
        attachedWith([ended(OutcomeCode.CANCELLED, { executed: WireExecuted.UNKNOWN })]),
      ),
    ).toEqual(ostrelFailure({ code: 'CANCELLED', executed: 'unknown' }));
  });

  it('lists the broadcast capability again where the stream of an attached broadcast breaks, and reads the branches on the new stream', async () => {
    const { w, attaching: pending, attach } = await attaching();
    attach.open();
    attach.write(accepted());
    const attached = await bounded('the attach answer', pending);
    if (!attached.running) {
      throw new Error('the broadcast was running');
    }
    const collecting = attached.branches.collect();

    attach.finish(0);
    await bounded(
      'the sdk to wait to attach again',
      w.manual.untilAsleep(waits.reattachBackoff, 1),
    );
    w.manual.advance(60_000);
    const again = await bounded('the second attach', w.peer.nextStream());
    expect(again.headers['ostrel-capabilities']).toBe(BROADCAST_CAPABILITIES);
    again.open();
    again.write(accepted());
    again.write(branchFrame('east', responseBytes('e')));
    again.write(
      decisionFrame(OutcomeCode.OK, responseBytes('chosen'), [
        { group: 'east', payload: responseBytes('e') },
      ]),
    );
    const collected = await bounded('the collect', collecting);
    expect(collected.branches.map((branch) => branch.responder)).toEqual(['east']);
  });

  it('rejects with the failure of the attach where the gateway refuses it', async () => {
    const { attaching: pending, attach } = await attaching();
    attach.trailersOnly(5, 'no such call');
    expect(await thrownFailure(bounded('the attach answer', pending))).toEqual(
      ostrelFailure({
        code: 'UNAVAILABLE',
        executed: 'unknown',
        detail:
          "the call's stream broke before Ostrel accepted the call, which may have admitted it already: the gateway ended the call's stream NOT_FOUND: no such call",
        interruption: { kind: 'before_accepted', cause: { kind: 'rpc', code: 'NOT_FOUND' } },
      }),
    );
  });

  it.each([
    ['an id that is no call id', 'nope', undefined, '`nope` is no call id'],
    [
      'a timeout that is nothing',
      CALL_ID,
      { timeoutMs: 0 },
      'the timeout of the call is not valid: a call timeout must be longer than no time at all',
    ],
  ])('is refused for %s, as rejected and not run', async (_what, callId, options, why) => {
    const w = await streamWorld();
    expect(await thrownFailure(w.ostrel.attachBranches(announceOp, callId, options))).toEqual(
      refusedFor(why),
    );
    expect(w.peer.streamsReceived).toBe(0);
  });
});
