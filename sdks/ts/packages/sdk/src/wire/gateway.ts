import { create, fromBinary, toBinary, type Message } from '@bufbuild/protobuf';
import type { GenMessage } from '@bufbuild/protobuf/codegenv2';

import type { Bounds } from '../bounds.js';
import type { ReconnectBackoff } from '../backoff.js';
import { durationOfMs, msOfDuration } from '../duration.js';
import { Interruption, ProtocolViolation, StreamBroken } from '../outcome.js';
import { snapshotOf, type CallSnapshot } from '../snapshot.js';
import { Elapsed, waits, type Time, type Wait } from '../time.js';
import type { AccessToken, TokenError } from '../token.js';
import { CallStream } from './call-stream.js';
import {
  ConnectFailed,
  ConnectionUnavailable,
  type StreamClosure,
  type WireStream,
} from './connection.js';
import {
  AttachClientFrameSchema,
  CallHeaderSchema,
  CallStatusSchema,
  CancelResponseSchema,
  InvokeClientFrameSchema,
  type AttachHeader,
  type CallHeader,
  type CallStatus,
  type CancelRequest,
  type GetCallRequest,
} from './gen/ostrel/gateway/v1/gateway_pb.js';
import { CancelRequestSchema, GetCallRequestSchema } from './gen/ostrel/gateway/v1/gateway_pb.js';
import { MessageReader, encodeMessage, statusOf, type RpcCode } from './grpc.js';
import type { Generation, Pool } from './pool.js';

const SERVICE = '/ostrel.gateway.v1.Gateway';
/** The features a caller that reads the stream for one result lists. */
export const CAPABILITIES = 'attach,cancel_by_key,moved,progress';
/** The features a caller lists when it follows a broadcast's branches. */
export const BROADCAST_CAPABILITIES = 'attach,broadcast,cancel_by_key,moved,progress';
/** The feature a caller lists when it opens a streaming call. */
export const STREAM_CAPABILITIES = 'streams';
/** How many times a cancel or a status read is asked of nodes that do not answer. */
const READ_ASKINGS = 3;
const HTTP_OK = 200;
const HEADER_VALUE = /^[\x21-\x7e]+$/u;

/** What the handle that reads a call's stream can follow, which the rpc that opened the stream lists as its features. */
export type Following = 'result' | 'branches' | 'streams';

type Link = 'shared' | 'fresh';

/** Where the access tokens of a gateway come from. */
export interface Tokens {
  token(): Promise<AccessToken>;
  renew(): void;
}

export interface GatewayOptions {
  readonly pool: Pool;
  readonly tokens: Tokens;
  readonly time: Time;
  readonly bounds: Bounds;
  /** The waits between the streams a caller opens for one call after a failed one. */
  readonly backoff: ReconnectBackoff;
  /** What every rpc names itself with in its `ostrel-sdk` metadata. */
  readonly sdk: string;
}

/**
 * What the sendings of one call prove: every sending that was not proven never written may have reached a node, and
 * one still in flight is such a sending, so a call ran for all its sendings prove only while none may have been written.
 */
export class Sendings {
  #unproven = false;
  #inFlight = 0;

  begin(): void {
    this.#inFlight += 1;
  }

  end(provenNeverWritten: boolean): void {
    this.#inFlight -= 1;
    this.#unproven ||= !provenNeverWritten;
  }

  get mayHaveBeenWritten(): boolean {
    return this.#unproven || this.#inFlight > 0;
  }
}

/** An open call stream and the connection it was opened on, which is the one to give up when the stream breaks. */
export interface Opened {
  readonly stream: CallStream;
  readonly generation: Generation;
}

type RpcFailure =
  | {
      readonly kind: 'refused';
      readonly code: RpcCode;
      readonly neverWritten: boolean;
      readonly status: string;
    }
  | { readonly kind: 'unwritten'; readonly status: string }
  | { readonly kind: 'no_node_answered' }
  | { readonly kind: 'no_token'; readonly cause: TokenError }
  | { readonly kind: 'violated'; readonly violation: ProtocolViolation };

/** Why an rpc on the gateway answered no result. */
export class RpcFailed extends Error {
  override readonly name = 'RpcFailed';

  private constructor(
    readonly failure: RpcFailure,
    message: string,
  ) {
    super(message);
  }

  /** The status the gateway answered; `neverWritten` says the request provably reached no node. */
  static refused(code: RpcCode, message: string, neverWritten: boolean): RpcFailed {
    return new RpcFailed(
      { kind: 'refused', code, neverWritten, status: message },
      `the gateway answered ${code}: ${message}`,
    );
  }

  /** Every sending of an `Invoke` was proven never written, so no node can have run the call. */
  static unwritten(message: string): RpcFailed {
    return new RpcFailed(
      { kind: 'unwritten', status: message },
      `no sending of the request reached a node: ${message}`,
    );
  }

  /** This failure as {@link RpcFailed.unwritten} where it proves its sending never written, and itself otherwise. */
  asSending(): RpcFailed {
    return this.failure.kind === 'refused' && this.failure.neverWritten
      ? RpcFailed.unwritten(this.failure.status)
      : this;
  }

  /** A node accepted the connection and answered nothing within the bound of an attempt. */
  static noNodeAnswered(): RpcFailed {
    return new RpcFailed(
      { kind: 'no_node_answered' },
      'no node answered within the bound of an attempt',
    );
  }

  static noToken(cause: TokenError): RpcFailed {
    return new RpcFailed(
      { kind: 'no_token', cause },
      `the caller has no access token: ${cause.message}`,
    );
  }

  static violated(violation: ProtocolViolation): RpcFailed {
    return new RpcFailed(
      { kind: 'violated', violation },
      `the gateway broke the call protocol: ${violation.message}`,
    );
  }

  /** No connection could be made, so nothing was written. */
  static fromConnect(failed: ConnectFailed | ConnectionUnavailable): RpcFailed {
    return RpcFailed.refused('UNAVAILABLE', failed.message, true);
  }

  get neverWritten(): boolean {
    return this.failure.kind === 'refused' && this.failure.neverWritten;
  }

  get code(): RpcCode | undefined {
    return this.failure.kind === 'refused' ? this.failure.code : undefined;
  }

  /** What the sdk stood in for Ostrel with when the rpc that was to accept a call failed. */
  beforeAccepted(): Interruption {
    const { failure } = this;
    switch (failure.kind) {
      case 'no_token':
        return Interruption.unauthenticated(failure.cause);
      case 'refused':
        return Interruption.beforeAccepted(StreamBroken.rpc(failure.code, failure.status));
      case 'unwritten':
        return Interruption.beforeAccepted(StreamBroken.neverWritten(failure.status));
      case 'no_node_answered':
        return Interruption.beforeAccepted(StreamBroken.noNodeAnswered());
      case 'violated':
        return Interruption.protocol(failure.violation);
    }
  }

  /** What the sdk stood in for Ostrel with when the rpc that was to attach to an accepted call failed. */
  onAttach(): Interruption {
    return this.failure.kind === 'no_token'
      ? Interruption.attachUnauthenticated(this.failure.cause)
      : this.beforeAccepted();
  }
}

/** Whether the error is the failure of an rpc. */
export function isRpcFailed(error: unknown): error is RpcFailed {
  return error instanceof RpcFailed;
}

/** The header with `timeoutMs` as its timeout. */
export function withTimeout(header: CallHeader, timeoutMs: number): CallHeader {
  return create(CallHeaderSchema, { ...header, timeout: durationOfMs(timeoutMs) });
}

/** The header with the timeout cut to what is left of it after `spentMs`, or nothing once none is left. */
export function withTimeLeft(header: CallHeader, spentMs: number): CallHeader | undefined {
  const timeout = msOfDuration(header.timeout);
  if (timeout === undefined) {
    return header;
  }
  const leftMs = timeout - spentMs;
  return leftMs > 0 ? withTimeout(header, leftMs) : undefined;
}

function refusedBy(closure: StreamClosure): RpcFailed {
  const status = statusOf(closure);
  return RpcFailed.refused(
    status?.code ?? 'UNAVAILABLE',
    status?.message ?? 'the connection ended before the node answered',
    closure.neverWritten,
  );
}

interface Sending {
  readonly path: string;
  readonly capabilities: string;
  /** The bytes of the message the rpc opens with. */
  readonly first: Uint8Array;
  /** What `start` makes of the stream once the node answered. */
  readonly kind: 'stream' | 'unary';
  readonly detach: Uint8Array;
  /** The timer that gives up on a node that does not answer. */
  readonly wait: Wait;
  /** What this sending adds to the proof of what the call's sendings reached. */
  readonly sendings?: Sendings;
}

/** One gateway listener as a client speaks to it: the rules every rpc on it follows. */
export class Gateway {
  readonly #pool: Pool;
  readonly #tokens: Tokens;
  readonly #time: Time;
  readonly #bounds: Bounds;
  readonly #backoff: ReconnectBackoff;
  readonly #sdk: string;

  constructor(options: GatewayOptions) {
    this.#pool = options.pool;
    this.#tokens = options.tokens;
    this.#time = options.time;
    this.#bounds = options.bounds;
    this.#backoff = options.backoff;
    this.#sdk = options.sdk;
  }

  get time(): Time {
    return this.#time;
  }

  get bounds(): Bounds {
    return this.#bounds;
  }

  get backoff(): ReconnectBackoff {
    return this.#backoff;
  }

  /** What a responder opens its Session with: the connections, tokens, time and bounds of this gateway. */
  get sessionLink(): {
    readonly pool: Pool;
    readonly tokens: Tokens;
    readonly time: Time;
    readonly bounds: Bounds;
    readonly sdk: string;
  } {
    return {
      pool: this.#pool,
      tokens: this.#tokens,
      time: this.#time,
      bounds: this.#bounds,
      sdk: this.#sdk,
    };
  }

  /** The wall clock, in milliseconds, which the deadline of an accepted call is read against. */
  wallMs(): number {
    return this.#time.wallMs();
  }

  /**
   * Opens the call's `Invoke` stream. A request proved never written is sent once more on a connection of its own,
   * while the call's own deadline leaves room, with the header it had less the time already spent.
   */
  async invoke(
    header: CallHeader,
    following: Following,
    sendings: Sendings = new Sendings(),
  ): Promise<Opened> {
    const started = this.#time.now();
    const renewed = { done: false };
    try {
      return await this.#invokeBounded(header, following, 'shared', renewed, sendings);
    } catch (error) {
      if (!(error instanceof RpcFailed) || !error.neverWritten) {
        throw error;
      }
      const left = withTimeLeft(header, this.#time.now() - started);
      if (left === undefined) {
        throw sendings.mayHaveBeenWritten ? error : error.asSending();
      }
      try {
        return await this.#invokeBounded(left, following, 'fresh', renewed, sendings);
      } catch (second) {
        throw second instanceof RpcFailed && !sendings.mayHaveBeenWritten
          ? second.asSending()
          : second;
      }
    }
  }

  /** Opens an `Attach` stream on the call; given up when no node answers within `boundMs`, if one is named. */
  async attach(
    header: AttachHeader,
    following: Following,
    boundMs?: number,
    wait: Wait = waits.rpcAttempt,
  ): Promise<Opened> {
    const first = toBinary(
      AttachClientFrameSchema,
      create(AttachClientFrameSchema, { frame: { case: 'header', value: header } }),
    );
    const detach = toBinary(
      AttachClientFrameSchema,
      create(AttachClientFrameSchema, { frame: { case: 'detach', value: {} } }),
    );
    return this.#authenticated(boundMs, 'shared', {
      path: `${SERVICE}/Attach`,
      capabilities: capabilitiesOf(following),
      first,
      detach,
      kind: 'stream',
      wait,
    }) as Promise<Opened>;
  }

  /**
   * Opens the `Invoke` stream of a streaming call: one sending, never sent again on a connection of its own, since a
   * streaming call is never submitted twice. Nothing it fails with proves the request never written.
   */
  async invokeStreaming(header: CallHeader): Promise<Opened> {
    const call = msOfDuration(header.timeout);
    const bound =
      call === undefined ? this.#bounds.attemptMs : Math.min(call, this.#bounds.attemptMs);
    return (await this.#asked(
      bound,
      'shared',
      { done: false },
      {
        path: `${SERVICE}/Invoke`,
        capabilities: capabilitiesOf('streams'),
        first: toBinary(
          InvokeClientFrameSchema,
          create(InvokeClientFrameSchema, { frame: { case: 'header', value: header } }),
        ),
        detach: new Uint8Array(),
        kind: 'stream',
        wait: waits.rpcAttempt,
      },
    )) as Opened;
  }

  /** Asks that the call the request selects stop, and answers where it stands afterwards. */
  async cancel(request: CancelRequest): Promise<CallSnapshot> {
    return this.#read('Cancel', CancelRequestSchema, request, statusOfCancelAnswer);
  }

  /** Where the call the request names stands. */
  async callStatus(request: GetCallRequest): Promise<CallSnapshot> {
    return this.#read('GetCall', GetCallRequestSchema, request, (answer) =>
      fromBinary(CallStatusSchema, answer),
    );
  }

  /** Fetches the token if the client holds none that is current, so that the bound of an rpc is what the node takes. */
  async holdToken(): Promise<void> {
    await this.#token();
  }

  /** Gives up the connection the rpcs share if it is `generation`, which the rpc that failed was sent on. */
  abandonConnection(generation: Generation | undefined): void {
    this.#pool.giveUp(generation);
  }

  async #invokeBounded(
    header: CallHeader,
    following: Following,
    link: Link,
    renewed: { done: boolean },
    sendings: Sendings,
  ): Promise<Opened> {
    await this.#token();
    const call = msOfDuration(header.timeout);
    const bound =
      call === undefined ? this.#bounds.attemptMs : Math.min(call, this.#bounds.attemptMs);
    return (await this.#asked(bound, link, renewed, {
      path: `${SERVICE}/Invoke`,
      capabilities: capabilitiesOf(following),
      first: toBinary(
        InvokeClientFrameSchema,
        create(InvokeClientFrameSchema, { frame: { case: 'header', value: header } }),
      ),
      detach: toBinary(
        InvokeClientFrameSchema,
        create(InvokeClientFrameSchema, { frame: { case: 'detach', value: {} } }),
      ),
      kind: 'stream',
      wait: waits.rpcAttempt,
      sendings,
    })) as Opened;
  }

  async #authenticated(
    boundMs: number | undefined,
    link: Link,
    sending: Sending,
  ): Promise<Opened | Uint8Array> {
    return this.#asked(boundMs, link, { done: false }, sending);
  }

  /** One asking, given up when no node answers within `boundMs`; a token the gateway refused is renewed once. */
  async #asked(
    boundMs: number | undefined,
    link: Link,
    renewed: { done: boolean },
    sending: Sending,
  ): Promise<Opened | Uint8Array> {
    for (;;) {
      try {
        return await this.#sendOnce(boundMs, link, sending);
      } catch (error) {
        if (error instanceof RpcFailed && error.code === 'UNAUTHENTICATED' && !renewed.done) {
          renewed.done = true;
          this.#tokens.renew();
          await this.#token();
          continue;
        }
        throw error;
      }
    }
  }

  async #sendOnce(
    boundMs: number | undefined,
    link: Link,
    sending: Sending,
  ): Promise<Opened | Uint8Array> {
    const token = await this.#token();
    const pool = link === 'fresh' ? this.#pool.fresh() : this.#pool;
    let held;
    try {
      held = await pool.connection();
    } catch (error) {
      throw RpcFailed.fromConnect(error as ConnectFailed);
    }
    const owned = link === 'fresh' ? held.connection : undefined;
    const open = (signal: AbortSignal): Promise<Opened | Uint8Array> =>
      this.#start(
        sending,
        token,
        held,
        owned === undefined
          ? undefined
          : () => {
              owned.close();
            },
        signal,
      );
    try {
      return boundMs === undefined
        ? await open(new AbortController().signal)
        : await this.#time.timeout(sending.wait, boundMs, open);
    } catch (error) {
      owned?.close();
      if (error instanceof Elapsed) {
        pool.giveUp(held.generation);
        throw RpcFailed.noNodeAnswered();
      }
      throw error;
    }
  }

  async #start(
    sending: Sending,
    token: AccessToken,
    held: {
      readonly connection: import('./connection.js').Connection;
      readonly generation: Generation;
    },
    onClosed: (() => void) | undefined,
    signal: AbortSignal,
  ): Promise<Opened | Uint8Array> {
    if (!HEADER_VALUE.test(token.expose())) {
      throw RpcFailed.refused('INVALID_ARGUMENT', 'the access token is no metadata value', false);
    }
    let wire: WireStream;
    try {
      wire = held.connection.request(sending.path, {
        authorization: `Bearer ${token.expose()}`,
        'ostrel-sdk': this.#sdk,
        'ostrel-capabilities': sending.capabilities,
      });
    } catch (error) {
      throw RpcFailed.fromConnect(error as ConnectionUnavailable);
    }
    const abandon = (): void => {
      wire.cancel();
    };
    signal.addEventListener('abort', abandon, { once: true });
    wire.write(encodeMessage(sending.first));
    if (sending.kind === 'unary') {
      wire.end();
      return this.#answer(wire);
    }
    const { sendings } = sending;
    sendings?.begin();
    try {
      const opened = await this.#opened(sending, wire, held.generation, onClosed, abandon, signal);
      sendings?.end(false);
      return opened;
    } catch (error) {
      sendings?.end(error instanceof RpcFailed && error.neverWritten);
      throw error;
    }
  }

  async #opened(
    sending: Sending,
    wire: WireStream,
    generation: Generation,
    onClosed: (() => void) | undefined,
    abandon: () => void,
    signal: AbortSignal,
  ): Promise<Opened> {
    const head = await wire.responded;
    if (
      head === undefined ||
      (head.grpcStatus !== undefined && head.grpcStatus !== 0) ||
      head.httpStatus !== HTTP_OK
    ) {
      wire.discard();
      throw refusedBy(await wire.closed);
    }
    signal.removeEventListener('abort', abandon);
    return {
      stream: new CallStream(wire, {
        time: this.#time,
        limitBytes: this.#bounds.maxDecodingMessageBytes,
        detach: sending.detach,
        ...(onClosed === undefined ? {} : { onClosed }),
      }),
      generation,
    };
  }

  /** The one message a unary rpc answers. */
  async #answer(wire: WireStream): Promise<Uint8Array> {
    const reader = new MessageReader(this.#bounds.maxDecodingMessageBytes);
    const messages: Uint8Array[] = [];
    try {
      for await (const chunk of wire.chunks()) {
        messages.push(...reader.push(chunk));
      }
    } catch {
      // the closure of the stream says what became of it
    }
    const closure = await wire.closed;
    const status = statusOf(closure);
    if (status?.code !== 'OK') {
      throw refusedBy(closure);
    }
    const [message] = messages;
    if (message === undefined) {
      throw RpcFailed.refused('INTERNAL', 'the gateway answered no call status', false);
    }
    return message;
  }

  /** An rpc safe to ask again (a read, and a cancel, which is idempotent): three askings, each given up on the attempt bound. */
  async #read<T extends Message>(
    method: string,
    schema: GenMessage<T>,
    request: T,
    callStatusOf: (answer: Uint8Array) => CallStatus,
  ): Promise<CallSnapshot> {
    await this.#token();
    const renewed = { done: false };
    for (let asking = 0; asking < READ_ASKINGS; asking += 1) {
      try {
        const answer = (await this.#asked(this.#bounds.attemptMs, 'shared', renewed, {
          path: `${SERVICE}/${method}`,
          capabilities: CAPABILITIES,
          first: toBinary(schema, request),
          detach: new Uint8Array(),
          kind: 'unary',
          wait: waits.rpcAttempt,
        })) as Uint8Array;
        return this.#snapshot(answer, callStatusOf);
      } catch (error) {
        if (!(error instanceof RpcFailed) || error.failure.kind !== 'no_node_answered') {
          throw error;
        }
      }
    }
    throw RpcFailed.noNodeAnswered();
  }

  #snapshot(answer: Uint8Array, callStatusOf: (answer: Uint8Array) => CallStatus): CallSnapshot {
    try {
      return snapshotOf(callStatusOf(answer));
    } catch (error) {
      if (error instanceof RpcFailed) {
        throw error;
      }
      if (error instanceof ProtocolViolation) {
        throw RpcFailed.violated(error);
      }
      throw RpcFailed.refused(
        'INTERNAL',
        `the call status is no message: ${(error as Error).message}`,
        false,
      );
    }
  }

  async #token(): Promise<AccessToken> {
    try {
      return await this.#tokens.token();
    } catch (error) {
      throw RpcFailed.noToken(error as TokenError);
    }
  }
}

/** The call status a Cancel answers, one level down in its CancelResponse. */
function statusOfCancelAnswer(answer: Uint8Array): CallStatus {
  const { status } = fromBinary(CancelResponseSchema, answer);
  if (status === undefined) {
    throw RpcFailed.refused('INTERNAL', 'a cancel answered no call status', false);
  }
  return status;
}

function capabilitiesOf(following: Following): string {
  switch (following) {
    case 'result':
      return CAPABILITIES;
    case 'branches':
      return BROADCAST_CAPABILITIES;
    case 'streams':
      return STREAM_CAPABILITIES;
  }
}
