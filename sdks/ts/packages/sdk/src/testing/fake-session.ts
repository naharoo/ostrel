import { isMessage, type MessageShape } from '@bufbuild/protobuf';

import { deferred } from '../deferred.js';
import type { OpenedSession } from '../responder/serve.js';
import {
  DeregisterSchema,
  DrainSchema,
  GrantInvocationsSchema,
  HeartbeatSchema,
  HelloSchema,
  ReAuthSchema,
  RegisterSchema,
  ResultSchema,
  SessionCreditsSchema,
  SessionItemSchema,
  type SessionClientFrame,
  type SessionServerFrame,
} from '../wire/gen/ostrel/gateway/v1/gateway_pb.js';
import { SessionEnd, type SessionBroken } from '../wire/session-stream.js';

/** The message each frame kind of the responder carries, which `of` checks what it hands out against. */
const SCHEMAS = {
  hello: HelloSchema,
  register: RegisterSchema,
  deregister: DeregisterSchema,
  grant: GrantInvocationsSchema,
  heartbeat: HeartbeatSchema,
  result: ResultSchema,
  item: SessionItemSchema,
  streamCredits: SessionCreditsSchema,
  reauth: ReAuthSchema,
  drain: DrainSchema,
} as const;

type Item = { readonly frame: SessionServerFrame } | { readonly ended: SessionBroken };

/** A Session a test drives by hand: the frames the node sends, how it ends, and what the responder wrote. */
export class FakeSession implements OpenedSession {
  readonly sent: SessionClientFrame[] = [];
  finished = false;
  cancelled = false;
  room = 1_000;
  /** What a write fails with, once set. */
  failSendsWith: SessionBroken | undefined;
  /** What the node is found to have ended the Session with after a write found it closed. */
  endedByAnswer: SessionBroken = { kind: 'closed' };
  readonly #inbox: Item[] = [];
  #waiting: ((item: Item) => void) | undefined;
  #ended: SessionBroken | undefined;
  #watchers: (() => void)[] = [];
  #roomWaiters: (() => void)[] = [];

  /** The node sends a frame. */
  deliver(frame: SessionServerFrame): void {
    this.#push({ frame });
  }

  /** The node ends the Session, after the frames it sent. */
  end(broken: SessionBroken): void {
    this.#ended = broken;
    this.#push({ ended: broken });
  }

  #push(item: Item): void {
    const waiting = this.#waiting;
    if (waiting === undefined) {
      this.#inbox.push(item);
    } else {
      this.#waiting = undefined;
      waiting(item);
    }
  }

  async next(): Promise<SessionServerFrame> {
    const queued = this.#inbox.shift();
    const item =
      queued ??
      (this.#ended === undefined
        ? await new Promise<Item>((resolve) => {
            this.#waiting = resolve;
          })
        : { ended: this.#ended });
    if ('ended' in item) {
      throw new SessionEnd(item.ended);
    }
    return item.frame;
  }

  send(frame: SessionClientFrame): void {
    if (this.failSendsWith !== undefined) {
      throw new SessionEnd(this.failSendsWith);
    }
    this.sent.push(frame);
    for (const watcher of [...this.#watchers]) {
      watcher();
    }
  }

  roomForStreams(): number {
    return this.room;
  }

  moreRoom(): Promise<void> {
    if (this.room > 0) {
      return Promise.resolve();
    }
    const made = deferred();
    this.#roomWaiters.push(made.resolve);
    return made.promise;
  }

  /** The connection takes enough for `count` more stream frames. */
  makeRoom(count: number): void {
    this.room = count;
    for (const waiter of this.#roomWaiters.splice(0)) {
      waiter();
    }
  }

  finish(): void {
    this.finished = true;
  }

  cancel(): void {
    this.cancelled = true;
    if (this.#ended === undefined) {
      this.end({ kind: 'closed' });
    }
  }

  endedBy(): Promise<SessionBroken> {
    return Promise.resolve(this.endedByAnswer);
  }

  /** The kinds of the frames the responder wrote, in order. */
  get cases(): (string | undefined)[] {
    return this.sent.map((frame) => frame.frame.case);
  }

  /** The frames of one kind the responder wrote, in order. */
  of<K extends keyof typeof SCHEMAS>(kind: K): MessageShape<(typeof SCHEMAS)[K]>[] {
    const schema = SCHEMAS[kind];
    const found: MessageShape<(typeof SCHEMAS)[K]>[] = [];
    for (const { frame } of this.sent) {
      if (frame.case !== kind) {
        continue;
      }
      if (!isMessage(frame.value, schema)) {
        throw new Error(`a frame of kind ${kind} carries no ${schema.typeName}`);
      }
      found.push(frame.value);
    }
    return found;
  }

  /** Completes once what the responder wrote satisfies `holds`. */
  untilSent(holds: (sent: readonly SessionClientFrame[]) => boolean): Promise<void> {
    if (holds(this.sent)) {
      return Promise.resolve();
    }
    return new Promise((resolve) => {
      const check = (): void => {
        if (holds(this.sent)) {
          this.#watchers = this.#watchers.filter((watcher) => watcher !== check);
          resolve();
        }
      };
      this.#watchers.push(check);
    });
  }

  /** Completes once the responder wrote `count` frames of `kind`. */
  untilSentOf(kind: NonNullable<SessionClientFrame['frame']['case']>, count = 1): Promise<void> {
    return this.untilSent(
      (sent) => sent.filter((frame) => frame.frame.case === kind).length >= count,
    );
  }
}
