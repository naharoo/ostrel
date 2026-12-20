import { AsyncLocalStorage } from 'node:async_hooks';

import {
  ROOT_CONTEXT,
  baggageEntryMetadataFromString,
  context,
  propagation,
  trace,
  type BaggageEntry,
  type Context,
  type ContextManager,
  type TraceState,
} from '@opentelemetry/api';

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

/** A trace state that holds its header text as given: what the runtime reads is only that text. */
class FixedTraceState implements TraceState {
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

let installed = false;

/** Makes the OpenTelemetry context follow the async flow of the test; the API alone keeps none. */
export function installContextManager(): void {
  if (!installed) {
    context.setGlobalContextManager(new StorageContextManager());
    installed = true;
  }
}

export interface RemoteSpan {
  readonly traceId: string;
  readonly spanId: string;
  readonly sampled: boolean;
  readonly traceState?: string;
}

export interface RemoteTrace {
  /** The span the application is inside, if it is inside one. */
  readonly span?: RemoteSpan;
  /** Baggage members as written, in the order the application set them. */
  readonly baggage?: readonly (readonly [key: string, value: string, properties?: string])[];
}

/** The context an application is in when it is inside the remote span and baggage given. */
export function contextOf(remote: RemoteTrace): Context {
  let active = ROOT_CONTEXT;
  if (remote.span !== undefined) {
    const { span } = remote;
    active = trace.setSpanContext(active, {
      traceId: span.traceId,
      spanId: span.spanId,
      traceFlags: span.sampled ? 1 : 0,
      isRemote: true,
      ...(span.traceState === undefined
        ? {}
        : { traceState: new FixedTraceState(span.traceState) }),
    });
  }
  if (remote.baggage !== undefined) {
    const entries: Record<string, BaggageEntry> = {};
    for (const [key, value, properties] of remote.baggage) {
      entries[key] =
        properties === undefined
          ? { value }
          : { value, metadata: baggageEntryMetadataFromString(properties) };
    }
    active = propagation.setBaggage(active, propagation.createBaggage(entries));
  }
  return active;
}

/** Runs `run` as an application inside the context does. */
export function inContext<T>(active: Context, run: () => T): T {
  installContextManager();
  return context.with(active, run);
}
