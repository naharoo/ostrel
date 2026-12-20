import { Client, type Attachment } from './client.js';
import { CallSpan } from './propagation.js';
import { timeoutError } from './call.js';
import type { CallState, Executed } from './codes.js';
import { gatewayOf, type Surroundings } from './connect.js';
import type { ProgressReport } from './conversation.js';
import { cancelReasonOf, type CallHandle } from './handle.js';
import { isCallId } from './ids.js';
import { failureOfCompletion, type Completion } from './outcome.js';
import { preparedRawCall, RawArgumentError, type RawCall } from './raw-call.js';
import type { Settings } from './config.js';
import type { OstrelFailure } from './result.js';
import type { CallSnapshot } from './snapshot.js';
import type { Gateway } from './wire/gateway.js';

export { ReconnectBackoff } from './backoff.js';
export { SDK_NAME, SDK_VERSION } from './runtime.js';
export { Time, Wait, waits } from './time.js';
export type { TimeSource } from './time.js';
export { RawArgumentError } from './raw-call.js';
export type { Dedup, RawCall } from './raw-call.js';
export type { Settings, Surroundings };

/** How a call ended, as its raw bytes: the response, the error its op declares, or the failure of the call. */
export type RawCompletion =
  | { readonly kind: 'response'; readonly payload: Uint8Array }
  | {
      readonly kind: 'declared';
      readonly type: string;
      readonly payload: Uint8Array;
      readonly retryable: boolean;
      readonly message: string;
      readonly executed: Executed;
    }
  | { readonly kind: 'failed'; readonly failure: OstrelFailure };

export interface RawSnapshot {
  readonly callId: string;
  readonly op: string;
  readonly state: CallState;
  readonly cancelRequested: boolean;
  /** How the call ended, once it did and the status carries it. */
  readonly completion: RawCompletion | undefined;
}

export interface RawProgress {
  readonly percent: number | undefined;
  readonly message: string;
}

export type RawStarted =
  | { readonly ok: true; readonly handle: RawCallHandle }
  | { readonly ok: false; readonly failure: OstrelFailure };

export type RawAttachment =
  | { readonly ok: true; readonly running: true; readonly handle: RawCallHandle }
  | { readonly ok: true; readonly running: false; readonly completion: RawCompletion }
  | { readonly ok: false; readonly failure: OstrelFailure };

function completionOf(completion: Completion): RawCompletion {
  switch (completion.kind) {
    case 'response':
      return { kind: 'response', payload: new Uint8Array(completion.payload) };
    case 'declared': {
      const { error } = completion;
      return {
        kind: 'declared',
        type: error.typeName,
        payload: new Uint8Array(error.payload),
        retryable: error.retryable,
        message: error.message,
        executed: error.executed,
      };
    }
    case 'failed':
      return { kind: 'failed', failure: failureOfCompletion(completion.failure) };
  }
}

function snapshotOf(snapshot: CallSnapshot): RawSnapshot {
  return {
    callId: snapshot.callId,
    op: snapshot.op,
    state: snapshot.state,
    cancelRequested: snapshot.cancelRequested,
    completion: snapshot.completion === undefined ? undefined : completionOf(snapshot.completion),
  };
}

/** The reason of a cancel, or the refusal of one the gateway could not keep. */
function reasonOf(reason: string | undefined): string | undefined {
  if (reason === undefined) {
    return undefined;
  }
  try {
    return cancelReasonOf(reason);
  } catch (error) {
    throw new RawArgumentError((error as RangeError).message);
  }
}

/** A call the gateway accepted. */
export class RawCallHandle {
  readonly #handle: CallHandle;

  constructor(handle: CallHandle) {
    this.#handle = handle;
  }

  get callId(): string {
    return this.#handle.callId;
  }

  /** Whether the handle joined a call an earlier caller had made. */
  get attached(): boolean {
    return this.#handle.attached;
  }

  /** Whether the gateway said the op the call runs is deprecated. */
  get deprecated(): boolean {
    return this.#handle.deprecated;
  }

  async result(onProgress?: (report: RawProgress) => void): Promise<RawCompletion> {
    const observer =
      onProgress === undefined
        ? undefined
        : (report: ProgressReport): void => {
            onProgress({ percent: report.percent, message: report.message });
          };
    return completionOf(await this.#handle.result(observer));
  }

  async cancel(reason?: string): Promise<RawSnapshot> {
    const kept = reasonOf(reason);
    return snapshotOf(await this.#handle.cancel(kept));
  }

  detach(): Promise<void> {
    return this.#handle.detach();
  }
}

function attachedOf(attachment: Attachment): RawAttachment {
  return attachment.running
    ? { ok: true, running: true, handle: new RawCallHandle(attachment.handle) }
    : { ok: true, running: false, completion: completionOf(attachment.completion) };
}

/** The client of a caller that names its ops by id and carries payloads as bytes, which is what a driver of a port is. */
export class RawClient {
  readonly #client: Client;

  constructor(gateway: Gateway) {
    this.#client = new Client(gateway);
  }

  async start(call: RawCall): Promise<RawStarted> {
    const span = CallSpan.begin(call.op);
    let started;
    try {
      started = await this.#client.startIn(span, preparedRawCall(call));
    } finally {
      span.end();
    }
    return started.ok
      ? { ok: true, handle: new RawCallHandle(started.value) }
      : { ok: false, failure: failureOfCompletion(started.failure) };
  }

  async attach(
    callId: string,
    options: { readonly expectedOp?: string; readonly timeoutMs?: number },
  ): Promise<RawAttachment> {
    if (!isCallId(callId)) {
      throw new RawArgumentError(`\`${callId}\` is no call id`);
    }
    if (options.timeoutMs !== undefined) {
      const why = timeoutError(options.timeoutMs);
      if (why !== undefined) {
        throw new RawArgumentError(`the timeout of the call is not valid: ${why}`);
      }
    }
    const attached = await this.#client.attach(callId, options);
    return attached.ok
      ? attachedOf(attached.value)
      : { ok: false, failure: failureOfCompletion(attached.failure) };
  }

  async cancel(callId: string, reason?: string): Promise<RawSnapshot> {
    const kept = reasonOf(reason);
    return snapshotOf(await this.#client.cancel(callId, kept));
  }

  async cancelByKey(op: string, key: string, reason?: string): Promise<RawSnapshot> {
    const kept = reasonOf(reason);
    return snapshotOf(await this.#client.cancelByKey(op, key, kept));
  }

  async status(callId: string, withResult = false): Promise<RawSnapshot> {
    return snapshotOf(await this.#client.callStatus(callId, withResult));
  }
}

/** A raw client, connected as {@link connect} connects a client, with its first access token fetched. */
export async function connectRaw(
  settings: Settings = {},
  surroundings: Surroundings = {},
): Promise<RawClient> {
  return new RawClient(await gatewayOf(settings, surroundings));
}
