import { Client, type Attachment } from './client.js';
import { CallSpan } from './propagation.js';
import { timeoutError } from './call.js';
import type { CallState, Executed } from './codes.js';
import { gatewayOf, type Surroundings } from './connect.js';
import type { ProgressReport } from './conversation.js';
import type { CallHandle } from './handle.js';
import { isCallId } from './ids.js';
import { failureOfCompletion } from './outcome.js';
import { completionOf, reasonOf, snapshotOf } from './raw-snapshot.js';
import { preparedRawCall, RawArgumentError, type RawCall } from './raw-call.js';
import { RawStreams } from './raw-streams.js';
import type { Settings } from './config.js';
import type { OstrelFailure } from './result.js';
import type { Gateway } from './wire/gateway.js';
import { rawHandlers, type Handlers } from './ops.js';
import type { Serve } from './responder/serve.js';
import { serveThrough } from './responder/serve-through.js';
export { traceReport } from './responder/trace.js';
export { rawHandlers };
export type {
  Handled as RawHandled,
  RawIncoming as RawServedIncoming,
  RawSender as RawServedSender,
  Serving as RawServing,
  Start as RawServingStart,
} from './responder/serving.js';

export { ReconnectBackoff } from './backoff.js';
export { SDK_NAME, SDK_VERSION } from './runtime.js';
export { Time, Wait, waits } from './time.js';
export type { TimeSource } from './time.js';
export { RawArgumentError } from './raw-call.js';
export { RawBroadcast, RawItems, RawResponse, RawSender, RawStreams } from './raw-streams.js';
export type {
  RawBranch,
  RawBroadcastAttachment,
  RawBroadcastStarted,
  RawCollected,
  RawEnd,
  RawItem,
  RawOpened,
  RawStreamCall,
} from './raw-streams.js';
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
  readonly #gateway: Gateway;
  readonly #client: Client;
  readonly #streams: RawStreams;

  constructor(gateway: Gateway) {
    this.#gateway = gateway;
    this.#client = new Client(gateway);
    this.#streams = new RawStreams(gateway);
  }

  /** A responder of these handlers, which serves through the Session of this client's gateway once it runs. */
  serve(handlers: Handlers): Serve {
    return serveThrough(this.#gateway, handlers);
  }

  /** The streaming calls and the broadcast of this client, which carry payloads as bytes. */
  streams(): RawStreams {
    return this.#streams;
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
