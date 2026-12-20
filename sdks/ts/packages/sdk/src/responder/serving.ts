import type { OpShape } from '../ops.js';
import type { Ctx } from './ctx.js';

/** What names the serving a handler entry carries, which only the runtime reads. */
export const servingKey: unique symbol = Symbol('ostrel.serving');

/** How a handler ended, in the terms the wire speaks: bytes, since the runtime holds no codec of an op. */
export type Handled =
  | { readonly kind: 'response'; readonly payload: Uint8Array }
  | {
      readonly kind: 'declared';
      readonly typeName: string;
      readonly payload: Uint8Array;
      readonly retryable: boolean;
      readonly message: string;
    }
  /** An error the op does not declare. `description` is for the responder's own log only. */
  | { readonly kind: 'undeclared'; readonly description: string }
  | { readonly kind: 'cancelled' };

/** The items of the caller of a streaming attempt, as bytes. Reading them throws what ends them. */
export interface RawIncoming {
  items(): AsyncIterable<Uint8Array>;
}

/** Where a handler writes the items of its call, as bytes. */
export interface RawSender {
  send(payload: Uint8Array): Promise<void>;
}

/** What an attempt hands the handler it starts. */
export type Start =
  | { readonly kind: 'unary'; readonly payload: Uint8Array }
  | {
      readonly kind: 'stream';
      readonly request: Uint8Array;
      readonly incoming: RawIncoming;
      readonly sender: RawSender;
    };

/** One op's handler as the runtime runs it. */
export interface Serving {
  readonly op: string;
  readonly shape: OpShape;
  run(ctx: Ctx, start: Start): Promise<Handled>;
}
