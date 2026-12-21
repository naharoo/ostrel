import type { ReconnectBackoff } from '../backoff.js';
import type { Bounds } from '../bounds.js';
import { deferred } from '../deferred.js';
import { instanceOf, must } from '../must.js';
import { isTransient } from '../wire/grpc.js';
import type { SessionClientFrame } from '../wire/gen/ostrel/gateway/v1/gateway_pb.js';
import { RpcFailed, type Tokens } from '../wire/gateway.js';
import { waits, type Time } from '../time.js';
import type { Handlers } from '../ops.js';
import { handlerSetOf } from './handlers.js';
import { consoleLog, type Log } from './log.js';
import { DEFAULT_DRAIN_TIMEOUT_MS, type Draft } from './registration.js';
import { Registrations } from './registrations.js';
import { ServeError } from './serve-error.js';
import {
  Responder,
  describeBroken,
  type Ended,
  type ReadySignal,
  type SessionPort,
} from './session.js';
import { Shutdown } from './shutdown.js';

/** How long a Session that opened with a renewed token must stay open for the node to be taken to accept that token. */
export const RENEWED_TOKEN_HELD_MS = 60_000;

/** A Session the responder reads and writes, which it also gives up. */
export interface OpenedSession extends SessionPort {
  cancel(): void;
}

/** What a responder needs of the client it serves through. */
export interface ServeDeps {
  readonly time: Time;
  readonly bounds: Bounds;
  readonly backoff: ReconnectBackoff;
  readonly tokens: Tokens;
  /** Opens the Session with its `Hello`; the signal gives the attempt up. */
  open(hello: SessionClientFrame, boundMs: number, signal: AbortSignal): Promise<OpenedSession>;
  readonly log?: Log;
}

/**
 * Completes when the node holds every registration of a responder, and rejects with the reason the responder ended
 * when it ended first. It completes once: a Session that is lost later does not undo it.
 */
export class Ready {
  readonly #promise: Promise<void>;

  constructor(promise: Promise<void>) {
    this.#promise = promise;
  }

  /** Waits for the responder, which must be run meanwhile, to be registered. */
  wait(): Promise<void> {
    return this.#promise;
  }
}

/** The labels of one registration: those of the whole responder it does not name itself, then its own. */
function withResponderLabels(
  responder: readonly (readonly [string, string])[],
  own: readonly (readonly [string, string])[],
): (readonly [string, string])[] {
  return [...responder.filter(([name]) => own.every(([declared]) => declared !== name)), ...own];
}

interface Declared {
  readonly handlers: Handlers;
  draft: Mutable<Draft>;
}

type Mutable<T> = { -readonly [K in keyof T]: T[K] };

function declaredOf(handlers: Handlers): Declared {
  return { handlers, draft: { drainTimeoutMs: DEFAULT_DRAIN_TIMEOUT_MS, labels: [] } };
}

/**
 * A responder that is built and not yet running: the handlers it serves, and the settings that can only narrow what a
 * node sends it. Nothing is checked until it runs, and nothing is sent before it is.
 *
 * A responder of several contracts declares one registration per contract with {@link Serve.andServe}; they are carried
 * by one Session. The settings below each narrow the registration declared last.
 */
export class Serve {
  readonly #deps: ServeDeps;
  readonly #declared: Declared[];
  #current: Declared;
  readonly #responderLabels: [string, string][] = [];
  #ready: { signal: ReadySignal } | undefined;
  #log: Log | undefined;

  constructor(deps: ServeDeps, handlers: Handlers) {
    this.#deps = deps;
    this.#current = declaredOf(handlers);
    this.#declared = [this.#current];
  }

  #last(): Declared {
    return this.#current;
  }

  /** Declares one more registration, of the handlers of another contract, which the settings that follow narrow instead of the one before. */
  andServe(handlers: Handlers): this {
    this.#current = declaredOf(handlers);
    this.#declared.push(this.#current);
    return this;
  }

  /** The group the responder serves in. */
  group(group: string): this {
    this.#last().draft.group = group;
    return this;
  }

  /** Serves only these ops of the handlers, instead of all of them. */
  only(ops: readonly string[]): this {
    this.#last().draft.only = [...ops];
    return this;
  }

  /** How many invocations the responder takes on at once. */
  capacity(capacity: number): this {
    this.#last().draft.capacity = capacity;
    return this;
  }

  /** How long a responder that shuts down waits for its handlers before it stops them. */
  drainTimeoutMs(timeoutMs: number): this {
    this.#last().draft.drainTimeoutMs = timeoutMs;
    return this;
  }

  /** One label the registration declared last carries, such as its `zone`. */
  label(name: string, value: string): this {
    this.#last().draft.labels = [...this.#last().draft.labels, [name, value]];
    return this;
  }

  /**
   * Where the responder writes what it has to say about itself, at every level. Without one it keeps warnings and
   * errors on the console and drops the rest, so that a library nobody asked for words from stays quiet — which
   * also means that what it says about a session it lost, and about reconnecting, is said to nobody.
   */
  logTo(log: Log): this {
    this.#log = log;
    return this;
  }

  /** One label every registration of the responder carries; a registration that declares the same name itself keeps its own value. */
  responderLabel(name: string, value: string): this {
    this.#responderLabels.push([name, value]);
    return this;
  }

  /**
   * A signal that completes once the node accepted every registration of the responder, which a program awaits before
   * it relies on being served. It is the signal of the responder that runs: asking again replaces the one given
   * before, which then fails as a responder that never ran does.
   */
  ready(): Ready {
    this.#ready?.signal.fail(ServeError.stoppedBeforeReady());
    const outcome = deferred<ServeError | undefined>();
    const promise = outcome.promise.then((error) => {
      if (error !== undefined) {
        throw error;
      }
    });
    promise.catch(() => undefined);
    this.#ready = {
      signal: {
        succeed: () => {
          outcome.resolve(undefined);
        },
        fail: (error) => {
          outcome.resolve(error);
        },
      },
    };
    return new Ready(promise);
  }

  /** Serves until a failure no other node would answer differently ends the responder. */
  run(): Promise<void> {
    return this.runUntil(undefined);
  }

  /**
   * Serves until `shutdown` aborts, then drains: the responder takes no more invocations, waits up to its drain timeout
   * for its handlers, gives up its registration and closes the session. A responder that lost its session keeps
   * reconnecting, with the backoff of the sdk, and resumes where it was.
   */
  async runUntil(shutdown: AbortSignal | undefined): Promise<void> {
    const ready = this.#ready?.signal;
    let registrations: Registrations;
    try {
      registrations = Registrations.of(
        this.#declared.map(({ handlers, draft }) => ({
          set: handlerSetOf(handlers),
          draft: { ...draft, labels: withResponderLabels(this.#responderLabels, draft.labels) },
        })),
      );
    } catch (error) {
      ready?.fail(must(error, instanceOf(ServeError)));
      throw error;
    }
    const deps = this.#log === undefined ? this.#deps : { ...this.#deps, log: this.#log };
    const stopping = new Shutdown(shutdown, registrations.longestDrainTimeoutMs(), deps.time);
    const responder = new Responder(
      {
        time: deps.time,
        tokens: deps.tokens,
        log: deps.log ?? consoleLog,
        welcomeWaitMs: deps.bounds.sessionOpenCapMs,
      },
      registrations,
      ready,
    );
    let failure: ServeError | undefined;
    try {
      await drive(deps, responder, stopping);
    } catch (error) {
      failure = must(error, instanceOf(ServeError));
    }
    responder.notReady(failure);
    if (failure !== undefined) {
      throw failure;
    }
  }
}

/** Whether a responder that shut down has no attempt left to wait for, so that nothing is gained by waiting to reconnect. */
function drainedOfEverything(shutdown: Shutdown, responder: Responder): boolean {
  return shutdown.requestedAtMs !== undefined && !responder.hasAttempts();
}

/**
 * How long one attempt to open a session may take after `unanswered` attempts in a row that no node answered. A
 * connection nobody answers never recovers by waiting, and a responder without a session serves nothing, so the first
 * attempt is given up early; each one after it waits twice as long, up to the bound of an attempt on a call, so that a
 * link that is only slow is eventually given the time it needs.
 */
export function sessionOpenBoundMs(unanswered: number, bounds: Bounds): number {
  return Math.min(
    bounds.sessionOpenStartMs * 2 ** Math.min(unanswered, 30),
    bounds.sessionOpenCapMs,
  );
}

/** Whether a session that could not be opened is worth opening again, which only what no other attempt would change is not. */
function transient(failed: RpcFailed, log: Log): void {
  const { failure } = failed;
  switch (failure.kind) {
    case 'no_node_answered':
      log.write(
        'info',
        'no node answered the session; the responder opens it again on a new connection',
      );
      return;
    case 'unwritten':
      log.write('info', `no node received the opening of the session: ${failure.status}`);
      return;
    case 'refused':
      if (isTransient(failure.code)) {
        log.write('info', `the node refused the session ${failure.code}: ${failure.status}`);
        return;
      }
      throw ServeError.refused(failure.code, failure.status);
    case 'no_token':
      if (failure.cause.isTransient) {
        log.write('info', `the responder has no access token yet: ${failure.cause.message}`);
        return;
      }
      throw ServeError.noToken(failure.cause);
    case 'violated':
      throw ServeError.refused('INTERNAL', failure.violation.message);
  }
}

const isRpcFailed = (error: unknown): error is RpcFailed => error instanceof RpcFailed;

type Opened =
  | { readonly kind: 'opened'; readonly stream: OpenedSession }
  | { readonly kind: 'failed'; readonly failed: RpcFailed };

async function drive(deps: ServeDeps, responder: Responder, shutdown: Shutdown): Promise<void> {
  const { time, bounds } = deps;
  const log = deps.log ?? consoleLog;
  let failures = 0;
  let unanswered = 0;
  let renewed = false;

  const pause = async (waitMs: number): Promise<void> => {
    let until = time.now() + waitMs;
    const deadline = shutdown.deadlineMs();
    if (deadline !== undefined) {
      until = Math.min(until, deadline);
    }
    const sleeping = new AbortController();
    const arms: Promise<unknown>[] = [
      time.sleepUntil(waits.reconnectBackoff, until, sleeping.signal).catch(() => undefined),
    ];
    if (shutdown.requestedAtMs === undefined) {
      arms.push(shutdown.requested());
    }
    await Promise.race(arms);
    sleeping.abort();
  };

  const backoff = async (): Promise<void> => {
    failures += 1;
    await pause(deps.backoff.after(failures));
  };

  for (;;) {
    const deadline = shutdown.deadlineMs();
    if (deadline !== undefined && (!responder.hasAttempts() || time.now() >= deadline)) {
      return;
    }
    const { hello, resuming } = responder.opening();
    const opening = new AbortController();
    const attempt: Promise<Opened> = deps
      .open(hello, sessionOpenBoundMs(unanswered, bounds), opening.signal)
      .then(
        (stream): Opened => ({ kind: 'opened', stream }),
        (error: unknown): Opened => {
          return { kind: 'failed', failed: must(error, isRpcFailed) };
        },
      );
    const sleeping = new AbortController();
    const arms: Promise<Opened | 'interrupted'>[] = [attempt];
    if (shutdown.requestedAtMs === undefined) {
      arms.push(shutdown.requested().then(() => 'interrupted' as const));
    }
    if (deadline !== undefined) {
      arms.push(
        time.sleepUntil(waits.reconnectDeadline, deadline, sleeping.signal).then(
          () => 'interrupted' as const,
          () => new Promise<never>(() => undefined),
        ),
      );
    }
    const opened = await Promise.race(arms);
    sleeping.abort();
    if (opened === 'interrupted') {
      opening.abort();
      void attempt.then((late) => {
        if (late.kind === 'opened') {
          late.stream.cancel();
        }
      });
      continue;
    }
    if (opened.kind === 'failed') {
      unanswered = opened.failed.failure.kind === 'no_node_answered' ? unanswered + 1 : 0;
      transient(opened.failed, log);
      await backoff();
      continue;
    }
    unanswered = 0;
    const sessionOpenedMs = time.now();
    let ended: Ended;
    try {
      ended = await responder.serveSession(opened.stream, resuming, shutdown);
    } finally {
      opened.stream.cancel();
    }
    switch (ended.kind) {
      case 'drained':
        return;
      case 'failed':
        throw ended.error;
      case 'go_away':
        failures = 0;
        if (!drainedOfEverything(shutdown, responder)) {
          await pause(ended.waitMs);
        }
        break;
      case 'broken': {
        const { broken } = ended;
        if (responder.wasRegistered()) {
          failures = 0;
        }
        log.write('info', `the responder reconnects: ${describeBroken(broken)}`);
        if (time.now() - sessionOpenedMs >= RENEWED_TOKEN_HELD_MS) {
          renewed = false;
        }
        if (broken.kind === 'rpc' && broken.code === 'UNAUTHENTICATED') {
          if (renewed) {
            throw ServeError.refused(broken.code, broken.message);
          }
          renewed = true;
          deps.tokens.renew();
        } else if (broken.kind === 'rpc' && !isTransient(broken.code)) {
          throw ServeError.refused(broken.code, broken.message);
        }
        if (!drainedOfEverything(shutdown, responder)) {
          await backoff();
        }
        break;
      }
    }
  }
}
