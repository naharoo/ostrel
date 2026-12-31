import { mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

import { ClientId, ServeError, StreamSendError } from '@naharoo/ostrel-sdk';
import {
  RawArgumentError,
  ReconnectBackoff,
  connectRaw,
  type RawAttachment,
  type RawBranch,
  type RawBroadcast,
  type RawEnd,
  type RawItems,
  type RawResponse,
  type RawSender,
  type RawStreamCall,
  type RawCall,
  type RawCallHandle,
  type RawClient,
  type RawCompletion,
  type RawSnapshot,
  type Dedup,
} from '@naharoo/ostrel-sdk/raw';

import { DriverClock } from './clock.js';
import { Responders, type Registration } from './responder.js';
import { TraceArgumentError, inTrace, installContextManager } from './trace.js';
import { unknownArgument } from './vocabulary.js';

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

function serveFailure(error: unknown): CommandError {
  const message = error instanceof Error ? error.message : String(error);
  if (error instanceof ServeError && error.reason !== undefined) {
    return new CommandError('serve', message, {
      kind: 'serve',
      message,
      reject_reason: error.reason.replace(/^REJECT_REASON_/, ''),
    });
  }
  return new CommandError('serve', message);
}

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

function known<T>(map: ReadonlyMap<string, T>, name: string, what: string): T {
  const found = map.get(name);
  if (found === undefined) {
    throw argument(`there is no ${what} named \`${name}\``);
  }
  return found;
}

/** A call that was never accepted is answered as the failure it ended with, which has no kind. */
function failed(failure: Parameters<typeof failureJson>[0]): CommandError {
  const body = failureJson(failure);
  return new CommandError('failure', 'the call was not accepted', body);
}

function endedJson(end: RawEnd): Json {
  return completionJson(end);
}

function branchJson(branch: RawBranch): Json {
  return { group: branch.group, completion: completionJson(branch.completion) };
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

/** The commands of the vocabulary, run against one client on a clock the driver moves. */
export class Driver {
  readonly #clock = new DriverClock();
  #client: RawClient | undefined;
  #draw = 0;
  readonly #handles = new Map<string, RawCallHandle>();
  readonly #streams = new Map<string, RawItems>();
  readonly #senders = new Map<string, RawSender>();
  readonly #responses = new Map<string, RawResponse>();
  readonly #broadcasts = new Map<string, RawBroadcast>();
  readonly #responders = new Responders();
  readonly #files: string;

  constructor() {
    this.#files = mkdtempSync(join(tmpdir(), 'ostrel-ts-driver-'));
    installContextManager();
  }

  async run(cmd: string, args: Arguments): Promise<Json> {
    const unknown = unknownArgument(cmd, args);
    if (unknown !== undefined) {
      throw argument(unknown);
    }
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

  /**
   * Waits for what `args` asks of `wait`: timers asleep now, or timers that have begun.
   *
   * `count` reads the present and `began` reads what has happened, so they are alternatives rather
   * than two bounds of one wait; asking for both names no single moment to wait for.
   */
  async #settle(wait: string, args: Arguments): Promise<{ asleep: number; ended: number }> {
    if (!('began' in args)) {
      return await this.#clock.asleep(wait, optionalNumber(args, 'count') ?? 1);
    }
    if ('count' in args) {
      throw argument('`count` and `began` are alternatives');
    }
    const begun = args['began'];
    if (typeof begun !== 'number' || !Number.isInteger(begun) || begun < 1) {
      throw argument('`began` is a positive whole number');
    }
    return await this.#clock.begun(wait, begun);
  }

  async #dispatch(cmd: string, args: Arguments): Promise<Json> {
    switch (cmd) {
      case 'advance':
        return { now_ms: await this.#clock.advance(number(args, 'ms')) };
      case 'asleep':
        return { ...(await this.#settle(text(args, 'wait'), args)) };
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
      case 'open_stream':
        return await this.#openStream(args);
      case 'send_item':
        return await this.#sendItem(args);
      case 'close_sender':
        return await this.#closeSender(args);
      case 'drop_sender':
        return await this.#dropSender(args);
      case 'next_item':
        return await this.#nextItem(args);
      case 'stream_response':
        return await this.#streamResponse(args);
      case 'cancel_stream':
        return await this.#cancelStream(args);
      case 'start_broadcast':
        return await this.#startBroadcast(args);
      case 'attach_broadcast':
        return await this.#attachBroadcast(args);
      case 'next_branch':
        return await this.#nextBranch(args);
      case 'collect_broadcast':
        return await this.#collectBroadcast(args);
      case 'serve':
        return this.#serve(args);
      case 'ready':
        return await this.#ready(args);
      case 'shutdown':
        return await this.#shutdown(args);
      case 'served':
        return await this.#served(args);
      case 'release':
        this.#responders.release(text(args, 'gate'));
        return { released: true };
      case 'warned':
        return { deprecated: this.#responders.deprecationWarnings() };
      case 'reports':
        return { reports: await this.#responders.reports(optionalNumber(args, 'count') ?? 1) };
      default:
        throw this.#unsupported(cmd);
    }
  }

  #unsupported(cmd: string): CommandError {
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
      throw argument(
        '`opening` and `first_item` belong to open_stream, not to a call that is no stream',
      );
    }
    return this.#plainCallOf(args);
  }

  #plainCallOf(args: Arguments): RawCall {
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

  /** A streaming call as the arguments say it. */
  #streamCallOf(args: Arguments): RawStreamCall {
    const firstItem = optionalText(args, 'first_item');
    return {
      ...this.#plainCallOf(args),
      ...(optionalFlag(args, 'opening') === true ? { opening: true } : {}),
      ...(firstItem === undefined ? {} : { firstItem: bytesOf(firstItem) }),
    };
  }

  async #openStream(args: Arguments): Promise<Json> {
    const name = text(args, 'stream');
    const call = this.#streamCallOf(args);
    const streams = this.#connected().streams();
    switch (text(args, 'pattern')) {
      case 'request_stream': {
        const opened = await this.#guarded(() => streams.requestStream(call));
        if (!opened.ok) {
          throw failed(opened.failure);
        }
        this.#streams.set(name, opened.stream);
        return { opened: { call_id: opened.callId } };
      }
      case 'stream_request': {
        const opened = await this.#guarded(() => streams.streamRequest(call));
        if (!opened.ok) {
          throw failed(opened.failure);
        }
        this.#senders.set(name, opened.stream.sender);
        this.#responses.set(name, opened.stream.response);
        return { opened: { call_id: opened.callId } };
      }
      case 'channel': {
        const opened = await this.#guarded(() => streams.channel(call));
        if (!opened.ok) {
          throw failed(opened.failure);
        }
        this.#senders.set(name, opened.stream.sender);
        this.#streams.set(name, opened.stream.items);
        return { opened: { call_id: opened.callId } };
      }
      default:
        throw argument(`the pattern \`${text(args, 'pattern')}\` is none`);
    }
  }

  #sender(args: Arguments): RawSender {
    return known(this.#senders, text(args, 'stream'), 'sender');
  }

  async #sendItem(args: Arguments): Promise<Json> {
    const sender = this.#sender(args);
    try {
      await sender.send(bytesOf(text(args, 'item')));
    } catch (error) {
      if (error instanceof StreamSendError) {
        throw new CommandError('send', error.message);
      }
      throw error;
    }
    return { sent: true };
  }

  async #closeSender(args: Arguments): Promise<Json> {
    await this.#sender(args).close();
    return { closed: true };
  }

  async #dropSender(args: Arguments): Promise<Json> {
    const name = text(args, 'stream');
    await known(this.#senders, name, 'sender').abandon();
    this.#senders.delete(name);
    return { dropped: true };
  }

  async #nextItem(args: Arguments): Promise<Json> {
    const step = await known(this.#streams, text(args, 'stream'), 'stream').next();
    if ('item' in step) {
      return { item: textOf(step.item) };
    }
    return { ended: step.ended === undefined ? null : endedJson(step.ended) };
  }

  async #streamResponse(args: Arguments): Promise<Json> {
    const name = text(args, 'stream');
    const response = known(this.#responses, name, 'response');
    this.#responses.delete(name);
    return { completion: completionJson(await response.result()) };
  }

  async #cancelStream(args: Arguments): Promise<Json> {
    const name = text(args, 'stream');
    const reason = optionalText(args, 'reason');
    const stream = this.#streams.get(name) ?? this.#responses.get(name);
    if (stream === undefined) {
      throw argument(`there is no stream named \`${name}\``);
    }
    return { snapshot: await this.#rpc(async () => snapshotJson(await stream.cancel(reason))) };
  }

  async #startBroadcast(args: Arguments): Promise<Json> {
    const name = text(args, 'handle');
    const started = await this.#guarded(() =>
      this.#connected().streams().startBroadcast(this.#streamCallOf(args)),
    );
    if (!started.ok) {
      throw failed(started.failure);
    }
    this.#broadcasts.set(name, started.broadcast);
    return { started: { call_id: started.broadcast.callId } };
  }

  async #attachBroadcast(args: Arguments): Promise<Json> {
    const name = text(args, 'handle');
    const timeoutMs = optionalNumber(args, 'timeout_ms');
    const attached = await this.#guarded(() =>
      this.#connected()
        .streams()
        .attachBroadcast(text(args, 'call_id'), timeoutMs === undefined ? {} : { timeoutMs }),
    );
    if (!attached.ok) {
      throw failed(attached.failure);
    }
    if (!attached.running) {
      return { started: { call_id: null } };
    }
    this.#broadcasts.set(name, attached.broadcast);
    return { started: { call_id: attached.broadcast.callId } };
  }

  async #nextBranch(args: Arguments): Promise<Json> {
    const branch = await known(this.#broadcasts, text(args, 'handle'), 'broadcast').next();
    return { branch: branch === undefined ? null : branchJson(branch) };
  }

  async #collectBroadcast(args: Arguments): Promise<Json> {
    const name = text(args, 'handle');
    const broadcast = known(this.#broadcasts, name, 'broadcast');
    this.#broadcasts.delete(name);
    const collected = await broadcast.collect();
    return {
      collected: {
        outcome: completionJson(collected.outcome),
        branches: collected.branches.map(branchJson),
      },
    };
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

  #registrationOf(args: Arguments): Registration {
    const ops = args['ops'];
    if (!Array.isArray(ops) || ops.some((op) => typeof op !== 'string')) {
      throw argument('the argument `ops` is no list of op names');
    }
    const group = optionalText(args, 'group');
    const capacity = optionalNumber(args, 'capacity');
    const drainTimeoutMs = optionalNumber(args, 'drain_timeout_ms');
    const labels = optionalTexts(args, 'labels');
    return {
      ops: ops.filter((op): op is string => typeof op === 'string'),
      ...(group === undefined ? {} : { group }),
      ...(capacity === undefined ? {} : { capacity }),
      ...(drainTimeoutMs === undefined ? {} : { drainTimeoutMs }),
      ...(labels === undefined ? {} : { labels }),
    };
  }

  #serve(args: Arguments): Json {
    const also = args['and'];
    if (also !== undefined && !Array.isArray(also)) {
      throw argument('the argument `and` is no list');
    }
    const more = (also ?? []).map((entry: unknown) => {
      if (typeof entry !== 'object' || entry === null || Array.isArray(entry)) {
        throw argument('an entry of the argument `and` is no object');
      }
      return this.#registrationOf(Object.fromEntries(Object.entries(entry)));
    });
    this.#responders.serve(this.#connected(), text(args, 'as'), [
      this.#registrationOf(args),
      ...more,
    ]);
    return { serving: true };
  }

  #responder(args: Arguments) {
    const running = this.#responders.get(text(args, 'serve'));
    if (running === undefined) {
      throw argument('no such responder');
    }
    return running;
  }

  async #ready(args: Arguments): Promise<Json> {
    try {
      await this.#responder(args).ready.wait();
    } catch (error) {
      if (error instanceof CommandError) {
        throw error;
      }
      throw serveFailure(error);
    }
    return { ready: true };
  }

  async #shutdown(args: Arguments): Promise<Json> {
    const running = this.#responder(args);
    running.stop.abort();
    return await this.#ended(running.ended);
  }

  async #served(args: Arguments): Promise<Json> {
    return await this.#ended(this.#responder(args).ended);
  }

  async #ended(ended: Promise<{ readonly error: Error | undefined }>): Promise<Json> {
    const { error } = await ended;
    if (error !== undefined) {
      throw serveFailure(error);
    }
    return { ended: true };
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
