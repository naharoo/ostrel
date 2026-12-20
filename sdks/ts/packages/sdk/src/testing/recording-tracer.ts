import {
  ROOT_CONTEXT,
  SpanStatusCode,
  trace,
  type Attributes,
  type AnyValue,
  type Context,
  type Span,
  type SpanContext,
  type SpanOptions,
  type SpanStatus,
  type Tracer,
  type TracerProvider,
} from '@opentelemetry/api';

export const CALL_SPAN_ID = 'b7ad6b7169203331';

/** A span as a test reads it: how it was started and what became of it. */
export class RecordedSpan implements Span {
  readonly name: string;
  readonly options: SpanOptions | undefined;
  readonly parent: SpanContext | undefined;
  readonly attributes: Record<string, AnyValue> = {};
  status: SpanStatus | undefined;
  ended = 0;
  readonly #context: SpanContext;

  constructor(name: string, options: SpanOptions | undefined, parent: Context) {
    this.name = name;
    this.options = options;
    this.parent = trace.getSpanContext(parent);
    this.#context = {
      traceId: this.parent?.traceId ?? '00000000000000000000000000000000',
      spanId: CALL_SPAN_ID,
      traceFlags: this.parent?.traceFlags ?? 0,
      ...(this.parent?.traceState === undefined ? {} : { traceState: this.parent.traceState }),
    };
  }

  spanContext(): SpanContext {
    return this.#context;
  }

  setAttribute(key: string, value: AnyValue): this {
    this.attributes[key] = value;
    return this;
  }

  setAttributes(attributes: Attributes): this {
    Object.assign(this.attributes, attributes);
    return this;
  }

  addEvent(): this {
    return this;
  }

  addLink(): this {
    return this;
  }

  addLinks(): this {
    return this;
  }

  setStatus(status: SpanStatus): this {
    this.status = status;
    return this;
  }

  updateName(): this {
    return this;
  }

  end(): void {
    this.ended += 1;
  }

  isRecording(): boolean {
    return true;
  }

  recordException(): void {
    return undefined;
  }
}

/** Registers a tracer provider whose spans a test can read, once for the process; the API accepts no second one. */
export function recordSpans(): readonly RecordedSpan[] {
  const spans: RecordedSpan[] = [];
  const tracer: Tracer = {
    startSpan: (name, options, parent) => {
      const span = new RecordedSpan(name, options, parent ?? ROOT_CONTEXT);
      spans.push(span);
      return span;
    },
    startActiveSpan: () => {
      throw new Error('the runtime starts no active span');
    },
  };
  const provider: TracerProvider = { getTracer: () => tracer };
  trace.setGlobalTracerProvider(provider);
  return spans;
}

export const ERROR_STATUS = SpanStatusCode.ERROR;
