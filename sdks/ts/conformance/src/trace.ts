import { AsyncLocalStorage } from 'node:async_hooks';

import {
  ROOT_CONTEXT,
  context,
  propagation,
  trace,
  type BaggageEntry,
  type Context,
  type ContextManager,
  type TraceState,
} from '@opentelemetry/api';

/** The context of an application that is itself traced: it follows the async flow, which the API alone does not. */
class StorageContextManager implements ContextManager {
  readonly #storage = new AsyncLocalStorage<Context>();

  active(): Context {
    return this.#storage.getStore() ?? ROOT_CONTEXT;
  }

  with<A extends unknown[], F extends (...args: A) => ReturnType<F>>(
    withContext: Context,
    fn: F,
    thisArg?: ThisParameterType<F>,
    ...args: A
  ): ReturnType<F> {
    return this.#storage.run(withContext, () => fn.call(thisArg, ...args));
  }

  bind<T>(_context: Context, target: T): T {
    return target;
  }

  enable(): this {
    return this;
  }

  disable(): this {
    this.#storage.disable();
    return this;
  }
}

/** A trace state that holds the header text it was given, which is all the runtime reads of it. */
class HeaderTraceState implements TraceState {
  readonly #header: string;

  constructor(header: string) {
    this.#header = header;
  }

  set(): TraceState {
    return this;
  }

  unset(): TraceState {
    return this;
  }

  get(): string | undefined {
    return undefined;
  }

  serialize(): string {
    return this.#header;
  }
}

export class TraceArgumentError extends Error {
  override readonly name = 'TraceArgumentError';
}

interface Remote {
  readonly traceparent: string;
  readonly tracestate: string;
  readonly baggage: string;
}

function remoteOf(value: unknown): Remote {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) {
    throw new TraceArgumentError('the argument `trace` is no object');
  }
  const member = (name: string, required: boolean): string => {
    const text: unknown = Object.entries(value).find(([key]) => key === name)?.[1];
    if (text === undefined && !required) {
      return '';
    }
    if (typeof text !== 'string') {
      throw new TraceArgumentError(`the member \`${name}\` of the argument \`trace\` is no text`);
    }
    return text;
  };
  return {
    traceparent: member('traceparent', true),
    tracestate: member('tracestate', false),
    baggage: member('baggage', false),
  };
}

const TRACEPARENT = /^00-([0-9a-f]{32})-([0-9a-f]{16})-([0-9a-f]{2})$/;

function baggageOf(header: string): Record<string, BaggageEntry> {
  const entries: Record<string, BaggageEntry> = {};
  for (const member of header.split(',')) {
    const [pair = ''] = member.split(';');
    const at = pair.indexOf('=');
    if (at > 0) {
      entries[pair.slice(0, at).trim()] = { value: decodeURIComponent(pair.slice(at + 1).trim()) };
    }
  }
  return entries;
}

let installed = false;

/** Makes the driver an application that is itself traced, so the context a handler runs in is the one the runtime made. */
export function installContextManager(): void {
  if (!installed) {
    context.setGlobalContextManager(new StorageContextManager());
    installed = true;
  }
}

/** Runs `run` as an application does that is inside the remote span and the baggage the argument `trace` names. */
export function inTrace<T>(named: unknown, run: () => T): T {
  const remote = remoteOf(named);
  const parsed = TRACEPARENT.exec(remote.traceparent);
  if (parsed === null) {
    throw new TraceArgumentError('the `traceparent` of the argument `trace` is not a traceparent');
  }
  installContextManager();
  const [, traceId = '', spanId = '', flags = ''] = parsed;
  const active = propagation.setBaggage(
    trace.setSpanContext(ROOT_CONTEXT, {
      traceId,
      spanId,
      traceFlags: Number.parseInt(flags, 16),
      isRemote: true,
      ...(remote.tracestate === '' ? {} : { traceState: new HeaderTraceState(remote.tracestate) }),
    }),
    propagation.createBaggage(baggageOf(remote.baggage)),
  );
  return context.with(active, run);
}
