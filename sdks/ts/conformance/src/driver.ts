import { mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

import { ClientId } from '@naharoo/ostrel-sdk';
import {
  RawArgumentError,
  ReconnectBackoff,
  connectRaw,
  type RawAttachment,
  type RawCall,
  type RawCallHandle,
  type RawClient,
  type RawCompletion,
  type RawSnapshot,
  type Dedup,
} from '@naharoo/ostrel-sdk/raw';

import { DriverClock } from './clock.js';
import { TraceArgumentError, inTrace } from './trace.js';

export type Json = null | boolean | number | string | Json[] | { [key: string]: Json };
export type Arguments = Readonly<Record<string, unknown>>;

/** The error a command answers with: `{kind, message}`, or a failure, which has no kind. */
export class CommandError extends Error {
  readonly body: Json;

  constructor(kind: string, message: string, body?: Json) {
    super(message);
    this.body = body ?? { kind, message };
  }
}

const textOf = (bytes: Uint8Array): string => new TextDecoder().decode(bytes);
const bytesOf = (text: string): Uint8Array => new TextEncoder().encode(text);

const argument = (message: string): CommandError => new CommandError('argument', message);

function required(args: Arguments, name: string): unknown {
  const value = args[name];
  if (value === undefined || value === null) {
    throw argument(`the argument \`${name}\` is missing`);
  }
  return value;
}

function text(args: Arguments, name: string): string {
  const value = required(args, name);
  if (typeof value !== 'string') {
    throw argument(`the argument \`${name}\` is no text`);
  }
  return value;
}

function optionalText(args: Arguments, name: string): string | undefined {
  return args[name] === undefined || args[name] === null ? undefined : text(args, name);
}

function number(args: Arguments, name: string): number {
  const value = required(args, name);
  if (typeof value !== 'number' || !Number.isFinite(value)) {
    throw argument(`the argument \`${name}\` is no number`);
  }
  return value;
}

function optionalNumber(args: Arguments, name: string): number | undefined {
  return args[name] === undefined || args[name] === null ? undefined : number(args, name);
}

function optionalFlag(args: Arguments, name: string): boolean | undefined {
  const value = args[name];
  if (value === undefined || value === null) {
    return undefined;
  }
  if (typeof value !== 'boolean') {
    throw argument(`the argument \`${name}\` is no boolean`);
  }
  return value;
}

function optionalTexts(args: Arguments, name: string): Record<string, string> | undefined {
  const value = args[name];
  if (value === undefined || value === null) {
    return undefined;
  }
  if (typeof value !== 'object' || Array.isArray(value)) {
    throw argument(`the argument \`${name}\` is no object`);
  }
  const entries = Object.entries(value as Record<string, unknown>);
  if (entries.some(([, member]) => typeof member !== 'string')) {
    throw argument(`the members of the argument \`${name}\` are no text`);
  }
  return Object.fromEntries(entries) as Record<string, string>;
}

const upper = (executed: string): string => executed.toUpperCase();

function completionJson(completion: RawCompletion): Json {
  switch (completion.kind) {
    case 'response':
      return { response: textOf(completion.payload) };
    case 'declared':
      return {
        declared: {
          type: completion.type,
          payload: textOf(completion.payload),
          retryable: completion.retryable,
          message: completion.message,
          executed: upper(completion.executed),
        },
      };
    case 'failed':
      return { failed: failureJson(completion.failure) };
  }
}

function failureJson(failure: {
  readonly code: string;
  readonly executed: string;
  readonly rejectReason: string | undefined;
  readonly detail: string | undefined;
  readonly detailCode: string | undefined;
  readonly attempts: number;
  readonly retryAfterMs: number | undefined;
}): Json {
  return {
    code: failure.code,
    executed: upper(failure.executed),
    reject_reason: failure.rejectReason ?? 'UNSPECIFIED',
    detail: failure.detail ?? '',
    detail_code: failure.detailCode ?? '',
    attempts: failure.attempts,
    retry_after_ms: failure.retryAfterMs ?? null,
  };
}

function snapshotJson(snapshot: RawSnapshot): Json {
  return {
    call_id: snapshot.callId,
    op: snapshot.op,
    state: snapshot.state,
    cancel_requested: snapshot.cancelRequested,
    completion: snapshot.completion === undefined ? null : completionJson(snapshot.completion),
  };
}

function dedupOf(args: Arguments): Dedup | undefined {
  const value = optionalText(args, 'dedup');
  if (value === undefined) {
    return undefined;
  }
  if (value !== 'header' && value !== 'generated' && value !== 'request') {
    throw argument(`the argument \`dedup\` is \`${value}\`, none of header, generated, request`);
  }
  return value;
}

const NOT_BUILT = (what: string): CommandError =>
  new CommandError(
    'unknown_command',
    `${what} is not built in this version of the TypeScript runtime`,
  );

const STREAMING = new Set([
  'open_stream',
  'send_item',
  'close_sender',
  'drop_sender',
  'next_item',
  'stream_response',
  'cancel_stream',
]);
const BROADCAST = new Set([
  'start_broadcast',
  'attach_broadcast',
  'next_branch',
  'collect_broadcast',
]);
const RESPONDER = new Set(['serve', 'ready', 'shutdown', 'served', 'release', 'reports']);

/** The commands of the vocabulary, run against one client on a clock the driver moves. */
export class Driver {
  readonly #clock = new DriverClock();
  #client: RawClient | undefined;
  #draw = 0;
  readonly #handles = new Map<string, RawCallHandle>();
  readonly #files: string;

  constructor() {
    this.#files = mkdtempSync(join(tmpdir(), 'ostrel-ts-driver-'));
  }

  async run(cmd: string, args: Arguments): Promise<Json> {
    const named = args['trace'];
    if (named === undefined) {
      return await this.#dispatch(cmd, args);
    }
    let dispatching: Promise<Json>;
    try {
      dispatching = inTrace(named, () => this.#dispatch(cmd, args));
    } catch (error) {
      throw error instanceof TraceArgumentError ? argument(error.message) : error;
    }
    return await dispatching;
  }

  async #dispatch(cmd: string, args: Arguments): Promise<Json> {
    switch (cmd) {
      case 'advance':
        return { now_ms: await this.#clock.advance(number(args, 'ms')) };
      case 'asleep':
        return {
          ...(await this.#clock.asleep(text(args, 'wait'), optionalNumber(args, 'count') ?? 1)),
        };
      case 'waits':
        return this.#clock.waits();
      case 'jitter':
        return this.#jitter(number(args, 'draw'));
      case 'connect':
        return await this.#connect(args);
      case 'call':
        return await this.#call(args);
      case 'start':
        return await this.#start(args);
      case 'attach':
        return await this.#attach(args);
      case 'result':
        return await this.#result(args);
      case 'cancel':
        return await this.#cancel(args);
      case 'detach':
        return await this.#detach(args);
      case 'cancel_call':
        return await this.#rpc(async (client) =>
          snapshotJson(await client.cancel(text(args, 'call_id'), optionalText(args, 'reason'))),
        ).then((snapshot) => ({ snapshot }));
      case 'cancel_by_key':
        return await this.#rpc(async (client) =>
          snapshotJson(
            await client.cancelByKey(
              text(args, 'op'),
              text(args, 'key'),
              optionalText(args, 'reason'),
            ),
          ),
        ).then((snapshot) => ({ snapshot }));
      case 'status':
        return await this.#rpc(async (client) =>
          snapshotJson(
            await client.status(text(args, 'call_id'), optionalFlag(args, 'with_result') ?? false),
          ),
        ).then((snapshot) => ({ snapshot }));
      default:
        throw this.#unsupported(cmd);
    }
  }

  #unsupported(cmd: string): CommandError {
    if (STREAMING.has(cmd)) {
      return NOT_BUILT('a streaming call');
    }
    if (BROADCAST.has(cmd)) {
      return NOT_BUILT('a broadcast');
    }
    if (RESPONDER.has(cmd)) {
      return NOT_BUILT('a responder');
    }
    return new CommandError('unknown_command', `\`${cmd}\` is no command of the driver`);
  }

  #jitter(draw: number): Json {
    if (!(draw >= 0 && draw < 1)) {
      throw argument('the argument `draw` must be at least 0 and below 1');
    }
    this.#draw = draw;
    return { draw };
  }

  #connected(): RawClient {
    if (this.#client === undefined) {
      throw new CommandError('not_connected', 'the client is not connected yet');
    }
    return this.#client;
  }

  async #connect(args: Arguments): Promise<Json> {
    const assertion = optionalText(args, 'assertion');
    const clientId = optionalText(args, 'client_id');
    let settings = {};
    if (assertion !== undefined) {
      const file = join(this.#files, 'assertion');
      writeFileSync(file, assertion);
      settings = {
        auth: 'federation',
        clientAssertionFile: file,
        ...(clientId === undefined ? {} : { clientId: ClientId.parse(clientId) }),
      };
    }
    try {
      this.#client = await connectRaw(settings, {
        time: this.#clock.time(),
        backoff: new ReconnectBackoff((window) => Math.floor(this.#draw * window)),
      });
    } catch (error) {
      const name = error instanceof Error ? error.name : '';
      const message = error instanceof Error ? error.message : String(error);
      const kind = ['ConfigError', 'EndpointError', 'BoundsError', 'PrivateKeyError'].includes(name)
        ? 'config'
        : 'connect';
      throw new CommandError(kind, message);
    }
    return { connected: true };
  }

  /** A call as the arguments say it, or why it cannot be one of this runtime. */
  #callOf(args: Arguments): RawCall {
    if (optionalFlag(args, 'opening') === true || args['first_item'] !== undefined) {
      throw NOT_BUILT('a streaming call');
    }
    const payload = optionalText(args, 'payload');
    const timeoutMs = optionalNumber(args, 'timeout_ms');
    const key = optionalText(args, 'key');
    const dedup = dedupOf(args);
    const onBehalfOf = optionalText(args, 'user_token');
    const targetGroup = optionalText(args, 'target_group');
    const metadata = optionalTexts(args, 'metadata');
    const requestType = optionalText(args, 'request_type');
    return {
      op: text(args, 'op'),
      ...(payload === undefined ? {} : { payload: bytesOf(payload) }),
      ...(timeoutMs === undefined ? {} : { timeoutMs }),
      ...(key === undefined ? {} : { key }),
      ...(dedup === undefined ? {} : { dedup }),
      ...(onBehalfOf === undefined ? {} : { onBehalfOf }),
      ...(targetGroup === undefined ? {} : { targetGroup }),
      ...(metadata === undefined ? {} : { metadata }),
      ...(requestType === undefined ? {} : { requestType }),
    };
  }

  async #started(
    args: Arguments,
  ): Promise<{ ok: true; handle: RawCallHandle } | { ok: false; ended: Json }> {
    const call = this.#callOf(args);
    const started = await this.#guarded(() => this.#connected().start(call));
    return started.ok ? started : { ok: false, ended: { failed: failureJson(started.failure) } };
  }

  async #call(args: Arguments): Promise<Json> {
    const started = await this.#started(args);
    if (!started.ok) {
      return { completion: started.ended };
    }
    return { completion: completionJson(await started.handle.result()) };
  }

  async #start(args: Arguments): Promise<Json> {
    const name = text(args, 'handle');
    const started = await this.#started(args);
    if (!started.ok) {
      return { ended: started.ended };
    }
    this.#handles.set(name, started.handle);
    return startedJson(started.handle);
  }

  async #attach(args: Arguments): Promise<Json> {
    const name = text(args, 'handle');
    const callId = text(args, 'call_id');
    const timeoutMs = optionalNumber(args, 'timeout_ms');
    const expectedOp = optionalText(args, 'expecting');
    const attached: RawAttachment = await this.#guarded(() =>
      this.#connected().attach(callId, {
        ...(expectedOp === undefined ? {} : { expectedOp }),
        ...(timeoutMs === undefined ? {} : { timeoutMs }),
      }),
    );
    if (!attached.ok) {
      return { ended: { failed: failureJson(attached.failure) } };
    }
    if (!attached.running) {
      return { ended: completionJson(attached.completion) };
    }
    this.#handles.set(name, attached.handle);
    return startedJson(attached.handle);
  }

  #handle(args: Arguments): { name: string; handle: RawCallHandle } {
    const name = text(args, 'handle');
    const handle = this.#handles.get(name);
    if (handle === undefined) {
      throw argument(`there is no handle named \`${name}\``);
    }
    return { name, handle };
  }

  async #result(args: Arguments): Promise<Json> {
    const { name, handle } = this.#handle(args);
    const withProgress = optionalFlag(args, 'progress') === true;
    const reports: Json[] = [];
    const completion = await handle.result(
      withProgress
        ? (report) => {
            reports.push({ percent: report.percent ?? null, message: report.message });
          }
        : undefined,
    );
    this.#handles.delete(name);
    return withProgress
      ? { completion: completionJson(completion), progress: reports }
      : { completion: completionJson(completion) };
  }

  async #cancel(args: Arguments): Promise<Json> {
    const { handle } = this.#handle(args);
    const reason = optionalText(args, 'reason');
    const snapshot = await this.#rpc(async () => snapshotJson(await handle.cancel(reason)));
    return { snapshot };
  }

  async #detach(args: Arguments): Promise<Json> {
    const { name, handle } = this.#handle(args);
    await handle.detach();
    this.#handles.delete(name);
    return { detached: true };
  }

  /** A call to the gateway that is no start: an argument the runtime refuses is one, any other failure an rpc. */
  async #rpc(work: (client: RawClient) => Promise<Json>): Promise<Json> {
    const client = this.#connected();
    try {
      return await work(client);
    } catch (error) {
      if (error instanceof CommandError) {
        throw error;
      }
      if (error instanceof RawArgumentError) {
        throw argument(error.message);
      }
      throw new CommandError('rpc', error instanceof Error ? error.message : String(error));
    }
  }

  async #guarded<T>(work: () => Promise<T>): Promise<T> {
    try {
      return await work();
    } catch (error) {
      if (error instanceof RawArgumentError) {
        throw argument(error.message);
      }
      throw error;
    }
  }
}

function startedJson(handle: RawCallHandle): Json {
  return {
    started: { call_id: handle.callId, attached: handle.attached, deprecated: handle.deprecated },
  };
}
