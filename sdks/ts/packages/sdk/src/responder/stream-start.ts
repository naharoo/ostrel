/** The exchange pattern of a streaming op. */
export type StreamKind = 'requestStream' | 'streamRequest' | 'channel';

/** What an invocation of a streaming op tells the responder about its channels. */
export interface StreamStart {
  readonly kind: StreamKind;
  /** Whether the call's first item travelled in the invocation, which is then item 1 of `up`. */
  readonly firstItemCarried: boolean;
  /** The grant of `down` in items and in bytes. */
  readonly credits: number;
  readonly creditBytes: number;
  /** The largest item the handler may send; the op's `max_item_bytes`. */
  readonly maxItemBytes: number;
  /** How many items the handler may send in all, none for no limit. */
  readonly maxItems: number | undefined;
}
