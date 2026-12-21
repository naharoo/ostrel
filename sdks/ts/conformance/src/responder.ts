import {
  IncomingError,
  SendError,
  type Cancelled,
  type Ctx,
  type Identity,
  type Log,
} from '@naharoo/ostrel-sdk';
import {
  rawHandlers,
  traceReport,
  type RawClient,
  type RawHandled,
  type RawServedIncoming,
  type RawServedSender,
  type RawServing,
  type RawServingStart,
} from '@naharoo/ostrel-sdk/raw';

import { CONTENT_HASH, DESCRIPTOR_SET } from './contract.js';
import type { Json } from './driver.js';

const SECRET = 'the secret the handler knew';

/**
 * Everything the responder has to say, on standard error, where the runner reads it and repeats it in the message
 * of a step that waited in vain. Standard output carries the protocol and nothing else.
 */
const toStandardError: Log = {
  write(level, message) {
    process.stderr.write(`${level}: ${message}\n`);
  },
};

const textOf = (bytes: Uint8Array): string => new TextDecoder().decode(bytes);
const bytesOf = (text: string): Uint8Array => new TextEncoder().encode(text);

/** What the handlers saw and the gates they wait at, which the scenarios read and release. */
class Observed {
  readonly #reports: Json[] = [];
  readonly #released = new Set<string>();
  #changed: (() => void)[] = [];

  report(report: Json): void {
    this.#reports.push(report);
    this.#notify();
  }

  release(gate: string): void {
    this.#released.add(gate);
    this.#notify();
  }

  #notify(): void {
    const waiting = this.#changed;
    this.#changed = [];
    for (const wake of waiting) {
      wake();
    }
  }

  #untilChanged(): Promise<void> {
    return new Promise((resolve) => {
      this.#changed.push(resolve);
    });
  }

  async passed(gate: string): Promise<void> {
    while (!this.#released.has(gate)) {
      await this.#untilChanged();
    }
  }

  async untilReports(count: number): Promise<Json[]> {
    while (this.#reports.length < count) {
      await this.#untilChanged();
    }
    return [...this.#reports];
  }
}

function attributeJson(
  name: string,
  value: ReturnType<NonNullable<Identity['attributes']>['get']>,
): Json {
  const flag = value?.asBool();
  if (flag !== undefined) {
    return { type: 'bool', value: flag };
  }
  const number = value?.asInt();
  if (number !== undefined) {
    return { type: 'int', value: number.toString() };
  }
  const word = value?.asString();
  if (word !== undefined) {
    return { type: 'string', value: word };
  }
  return { type: 'string_list', value: [...(value?.asStringList() ?? [name])] };
}

function identityJson(identity: Identity): Json {
  const attributes: Record<string, Json> = {};
  for (const [name, value] of identity.attributes?.entries() ?? []) {
    attributes[name] = attributeJson(name, value);
  }
  return {
    id: identity.id,
    labels: Object.fromEntries(identity.labels),
    attributes,
  };
}

function whyStopped(cancelled: Cancelled): Record<string, Json> {
  switch (cancelled.kind) {
    case 'requested':
      return { why: 'requested', reason: cancelled.reason };
    case 'stream_ended':
      return { why: 'stream_ended', code: cancelled.code, detail_code: cancelled.detailCode };
    case 'deadline_passed':
    case 'gone':
    case 'drain_timeout':
    case 'session_lost':
      return { why: cancelled.kind };
  }
}

function stopped(observed: Observed, ctx: Ctx, cancelled: Cancelled): void {
  observed.report({ cancelled: { call_id: ctx.callId, ...whyStopped(cancelled) } });
}

function incomingFailed(observed: Observed, error: unknown): void {
  if (!(error instanceof IncomingError)) {
    throw error;
  }
  observed.report(
    error.cancelled === undefined
      ? { incoming_failed: error.message }
      : { incoming_stopped: whyStopped(error.cancelled) },
  );
}

const response = (text: string): RawHandled => ({ kind: 'response', payload: bytesOf(text) });
const cancelled: RawHandled = { kind: 'cancelled' };

async function scripted(observed: Observed, ctx: Ctx, request: Uint8Array): Promise<RawHandled> {
  const requestText = textOf(request);
  observed.report({
    started: {
      call_id: ctx.callId,
      attempt: String(ctx.attempt),
      key: ctx.idempotencyKey ?? null,
      request: requestText,
      request_type: ctx.requestType,
      response_type: ctx.responseType,
      declared_errors: [...ctx.declaredErrors],
      tenant: ctx.tenant,
      client: identityJson(ctx.client),
      user: ctx.user === undefined ? null : identityJson(ctx.user),
      metadata: Object.fromEntries(ctx.metadata),
      forwarded_token: ctx.forwardedToken?.expose() ?? null,
      trace: traceReport(),
    },
  });
  const [verb, second, third] = splitTwice(requestText);
  const waitAt = async (gate: string): Promise<RawHandled> => {
    const first = await Promise.race([
      observed.passed(gate).then(() => 'passed' as const),
      ctx.cancelled(),
    ]);
    if (first === 'passed') {
      return response(`released:${gate}`);
    }
    stopped(observed, ctx, first);
    return cancelled;
  };
  switch (verb) {
    case 'gate':
      return second === undefined ? response(requestText) : waitAt(second);
    case 'cancel': {
      stopped(observed, ctx, await ctx.cancelled());
      return cancelled;
    }
    case 'cancelled_now':
      return cancelled;
    case 'reporting':
      if (second === undefined || third === undefined) {
        return response(requestText);
      }
      ctx.progress(percentOf(second), 'working');
      return waitAt(third);
    case 'app_error':
      return second === undefined
        ? response(requestText)
        : {
            kind: 'declared',
            typeName: second,
            payload: bytesOf(third ?? ''),
            retryable: true,
            message: '',
          };
    case 'fail':
      return { kind: 'undeclared', description: SECRET };
    case 'progress':
      if (second === undefined) {
        return response(requestText);
      }
      ctx.progress(percentOf(second), third ?? '');
      return response('progressed');
    case 'panic':
      throw new Error(SECRET);
    default:
      return response(requestText);
  }
}

function splitTwice(text: string): [string, string | undefined, string | undefined] {
  const first = text.indexOf(':');
  if (first < 0) {
    return [text, undefined, undefined];
  }
  const second = text.indexOf(':', first + 1);
  return second < 0
    ? [text.slice(0, first), text.slice(first + 1), undefined]
    : [text.slice(0, first), text.slice(first + 1, second), text.slice(second + 1)];
}

function percentOf(text: string): number | undefined {
  return /^[0-9]+$/.test(text) ? Number(text) : undefined;
}

function streamOf(start: RawServingStart): Extract<RawServingStart, { kind: 'stream' }> {
  if (start.kind !== 'stream') {
    throw new Error('a streaming op was started with no stream');
  }
  return start;
}

async function sendAll(
  observed: Observed,
  sender: RawServedSender,
  items: readonly Uint8Array[],
): Promise<boolean> {
  for (const item of items) {
    try {
      await sender.send(item);
    } catch (error) {
      if (!(error instanceof SendError)) {
        throw error;
      }
      observed.report({ send_failed: error.message });
      return false;
    }
  }
  return true;
}

async function readAll(
  observed: Observed,
  incoming: RawServedIncoming,
): Promise<string[] | undefined> {
  const items: string[] = [];
  try {
    for await (const item of incoming.items()) {
      items.push(textOf(item));
    }
  } catch (error) {
    incomingFailed(observed, error);
    return undefined;
  }
  return items;
}

function servingOf(observed: Observed, op: string): RawServing {
  switch (op) {
    case 'acme.orders.v1.Feed/Watch':
      return {
        op,
        shape: 'requestStream',
        run: async (ctx, start) => {
          const { request, sender } = streamOf(start);
          const requestText = textOf(request);
          observed.report({ started: { call_id: ctx.callId, request: requestText } });
          const items = requestText.split(',').filter((item) => item !== '');
          const sent = await sendAll(observed, sender, items.map(bytesOf));
          return sent ? { kind: 'response', payload: new Uint8Array() } : cancelled;
        },
      };
    case 'acme.orders.v1.Feed/Sync':
      return {
        op,
        shape: 'streamRequest',
        run: async (ctx, start) => {
          observed.report({ started: { call_id: ctx.callId } });
          const items = await readAll(observed, streamOf(start).incoming);
          if (items === undefined) {
            return cancelled;
          }
          observed.report({ items });
          return response(items.join(','));
        },
      };
    case 'acme.orders.v1.Feed/Chat':
      return {
        op,
        shape: 'channel',
        run: async (ctx, start) => {
          const { incoming, sender } = streamOf(start);
          observed.report({ started: { call_id: ctx.callId } });
          if (!(await sendAll(observed, sender, [bytesOf('hi')]))) {
            return cancelled;
          }
          return (await readAll(observed, incoming)) === undefined
            ? cancelled
            : { kind: 'response', payload: new Uint8Array() };
        },
      };
    default:
      return {
        op,
        shape: 'unary',
        run: (ctx, start) =>
          scripted(observed, ctx, start.kind === 'unary' ? start.payload : new Uint8Array()),
      };
  }
}

interface Running {
  readonly ready: { wait(): Promise<void> };
  readonly stop: AbortController;
  readonly ended: Promise<{ readonly error: Error | undefined }>;
}

/** The responders a driver started, which the commands `serve`, `ready`, `shutdown`, `served`, `release` and `reports` drive. */
export class Responders {
  readonly #observed = new Observed();
  readonly #running = new Map<string, Running>();

  serve(client: RawClient, name: string, registrations: readonly Registration[]): void {
    const [first, ...others] = registrations;
    if (first === undefined) {
      throw new Error('a responder serves at least one registration');
    }
    let serve = client.serve(this.#handlers(first.ops)).logTo(toStandardError);
    serve = settings(serve, first);
    for (const other of others) {
      serve = settings(serve.andServe(this.#handlers(other.ops)), other);
    }
    const ready = serve.ready();
    const stop = new AbortController();
    const ended = serve.runUntil(stop.signal).then(
      () => ({ error: undefined }),
      (error: unknown) => ({ error: error instanceof Error ? error : new Error(String(error)) }),
    );
    this.#running.set(name, { ready, stop, ended });
  }

  #handlers(ops: readonly string[]) {
    return rawHandlers(
      CONTENT_HASH,
      DESCRIPTOR_SET,
      ops.map((op) => servingOf(this.#observed, op)),
    );
  }

  get(name: string): Running | undefined {
    return this.#running.get(name);
  }

  release(gate: string): void {
    this.#observed.release(gate);
  }

  reports(count: number): Promise<Json[]> {
    return this.#observed.untilReports(count);
  }
}

export interface Registration {
  readonly ops: readonly string[];
  readonly group?: string;
  readonly capacity?: number;
  readonly drainTimeoutMs?: number;
  readonly labels?: Readonly<Record<string, string>>;
}

function settings<S extends ReturnType<RawClient['serve']>>(serve: S, from: Registration): S {
  if (from.group !== undefined) {
    serve.group(from.group);
  }
  if (from.capacity !== undefined) {
    serve.capacity(from.capacity);
  }
  if (from.drainTimeoutMs !== undefined) {
    serve.drainTimeoutMs(from.drainTimeoutMs);
  }
  for (const [name, value] of Object.entries(from.labels ?? {})) {
    serve.label(name, value);
  }
  return serve;
}
