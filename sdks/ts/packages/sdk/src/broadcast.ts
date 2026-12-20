import { create, equals, type Message } from '@bufbuild/protobuf';

import { resultOf } from './completion-result.js';
import type { CallHandle } from './handle.js';
import type { CallOptions, OpSpec } from './ops.js';
import {
  Failure,
  Interruption,
  OstrelCallError,
  ProtocolViolation,
  completionOfFinal,
  type Completion,
} from './outcome.js';
import type { BranchResult, Branches, Collected } from './streams.js';
import { BranchResultSchema, FinalSchema } from './wire/gen/ostrel/gateway/v1/gateway_pb.js';
import type { BranchResult as WireBranch } from './wire/gen/ostrel/gateway/v1/gateway_pb.js';

/** How a broadcast ended, with the branches it holds. */
interface Finished {
  readonly decided: boolean;
  readonly completion: Completion;
  readonly frames: readonly WireBranch[];
}

function failedWith(violation: ProtocolViolation): Completion {
  return { kind: 'failed', failure: Failure.interrupted(Interruption.protocol(violation)) };
}

/** The branches of a broadcast Ostrel accepted, as they end, and the decision that lists them all. */
export class BroadcastRun<Req extends Message, Res extends Message, E> implements Branches<Res, E> {
  readonly #handle: CallHandle;
  readonly #spec: OpSpec<Req, Res, E>;
  readonly #options: CallOptions | undefined;
  readonly #received: WireBranch[] = [];
  readonly #unyielded: WireBranch[] = [];
  /** The groups the stream numbered `stream` has carried. */
  #carried: { stream: number; groups: string[] } = { stream: 0, groups: [] };
  #finished: Finished | undefined;

  constructor(handle: CallHandle, spec: OpSpec<Req, Res, E>, options: CallOptions | undefined) {
    this.#handle = handle;
    this.#spec = spec;
    this.#options = options;
  }

  get callId(): string {
    return this.#handle.callId;
  }

  /**
   * TEST-ONLY and temporary: how the call ended, as the sdk holds it, with the interruption the public failure leaves out.
   * It is on no public interface; it goes once the public failure exposes the interruption (ADR 1011).
   */
  endedAs(): Completion | undefined {
    return this.#finished?.completion;
  }

  async cancel(reason?: string): Promise<void> {
    await this.#handle.cancel(reason);
  }

  detach(): Promise<void> {
    return this.#handle.detach();
  }

  /** How the call ended with every branch of it, waiting for the decision while the call can be followed. */
  async collect(): Promise<Collected<Res, E>> {
    while (this.#finished === undefined) {
      await this.#nextBranch();
    }
    const collected = this.#collected(this.#finished);
    if (this.#options?.throwOnError === true && !collected.outcome.ok) {
      throw new OstrelCallError(collected.outcome.failure);
    }
    return collected;
  }

  [Symbol.asyncIterator](): AsyncIterator<BranchResult<Res, E>, undefined> {
    return {
      next: async () => {
        const branch = await this.#nextBranch();
        return branch === undefined
          ? { done: true, value: undefined }
          : { done: false, value: branch };
      },
      return: () => Promise.resolve({ done: true, value: undefined }),
    };
  }

  /** The next branch to end, or nothing once the call is decided or cannot be followed any further. */
  async #nextBranch(): Promise<BranchResult<Res, E> | undefined> {
    for (;;) {
      const unyielded = this.#unyielded.shift();
      if (unyielded !== undefined) {
        return this.#resultOf(unyielded);
      }
      if (this.#finished !== undefined) {
        return undefined;
      }
      const step = await this.#handle.nextBroadcastStep(this.#options?.onProgress);
      switch (step.kind) {
        case 'branch': {
          const branch = this.#received_(step.frame, step.stream);
          if (branch !== undefined) {
            return branch;
          }
          break;
        }
        case 'decided':
          this.#decided(step.completion, step.listed);
          break;
        case 'ended':
          this.#finished = this.#endedAs(step.completion);
          break;
      }
    }
  }

  /** A branch the stream carried: yielded if it is new, and an error of the gateway if it repeats or changes. */
  #received_(frame: WireBranch, stream: number): BranchResult<Res, E> | undefined {
    if (this.#carried.stream !== stream) {
      this.#carried = { stream, groups: [] };
    }
    const repeatedOnStream = this.#carried.groups.includes(frame.group);
    const seen = this.#received.find((known) => known.group === frame.group);
    if (seen !== undefined && repeatedOnStream) {
      this.#finished = this.#violated(ProtocolViolation.branchRepeated(frame.group));
    } else if (seen !== undefined && !equals(BranchResultSchema, seen, frame)) {
      this.#finished = this.#violated(ProtocolViolation.branchChanged(frame.group));
    } else if (seen !== undefined) {
      this.#carried.groups.push(frame.group);
    } else if (frame.outcome === undefined) {
      this.#finished = this.#violated(ProtocolViolation.branchWithoutOutcome(frame.group));
    } else {
      this.#carried.groups.push(frame.group);
      this.#received.push(frame);
      return this.#resultOf(frame);
    }
    return undefined;
  }

  /** The decision of the call, if the branches it lists agree with those received. */
  #decided(completion: Completion, listed: readonly WireBranch[]): void {
    const carried = listed.length === 0 ? this.#received : listed;
    if (listed.length > 0) {
      for (const frame of this.#received) {
        const entry = listed.find((candidate) => candidate.group === frame.group);
        if (entry === undefined) {
          this.#finished = this.#violated(ProtocolViolation.branchNotInFinal(frame.group));
          return;
        }
        if (!equals(BranchResultSchema, entry, frame)) {
          this.#finished = this.#violated(ProtocolViolation.branchDiffersFromFinal(frame.group));
          return;
        }
      }
    }
    const withoutOutcome = carried.find((frame) => frame.outcome === undefined);
    if (withoutOutcome !== undefined) {
      this.#finished = this.#violated(ProtocolViolation.branchWithoutOutcome(withoutOutcome.group));
      return;
    }
    this.#unyielded.push(
      ...listed.filter((entry) => !this.#received.some((seen) => seen.group === entry.group)),
    );
    this.#finished = { decided: true, completion, frames: carried };
  }

  /** The call ended by a violation, which leaves the caller the branches received: nothing it was sent is lost. */
  #violated(violation: ProtocolViolation): Finished {
    return this.#endedAs(failedWith(violation));
  }

  /** The call ended as `completion` without a decision of Ostrel, with the branches received so far. */
  #endedAs(completion: Completion): Finished {
    return { decided: false, completion, frames: this.#received };
  }

  #resultOf(frame: WireBranch): BranchResult<Res, E> {
    const result = resultOf(
      this.#spec,
      completionOfFinal(create(FinalSchema, { outcome: frame.outcome, payload: frame.payload })),
    );
    return result.ok
      ? { responder: frame.group, ok: true, value: result.value }
      : { responder: frame.group, ok: false, failure: result.failure };
  }

  #collected(finished: Finished): Collected<Res, E> {
    return {
      callId: this.callId,
      branches: finished.frames.map((frame) => this.#resultOf(frame)),
      decided: finished.decided,
      outcome: resultOf(this.#spec, finished.completion),
    };
  }
}
