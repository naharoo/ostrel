/**
 * The responder fixture of the TypeScript SDK in the cross-language matrix: the five ops of the example contract,
 * answered as the matrix scripts them, each answer carrying this SDK's name.
 *
 * `--endpoint <url> --client-id <id> --secret <secret> --group <name>`. It prints `ready` once the node holds every
 * registration, or `not ready: <reason>`, and nothing else; it drains and exits on `SIGTERM`.
 */
import { create } from '@bufbuild/protobuf';
import {
  ClientId,
  ClientSecret,
  Endpoint,
  SDK_NAME,
  connect,
  type Incoming,
  type Sender,
} from '@naharoo/ostrel-sdk';

import {
  Feed,
  Notices,
  Orders,
  feedHandlers,
  noticesHandlers,
  ordersHandlers,
  type FeedHandler,
  type NoticesHandler,
  type OrdersHandler,
} from '../generated/acme/orders/v1/orders_ostrel.js';
import {
  CreateOrderResponseSchema,
  DigestSchema,
  OrderEventSchema,
  TotalSchema,
  type CancelOrderRequest,
  type CreateOrderRequest,
  type CreateOrderResponse,
  type Digest,
  type OrderEvent,
  type Total,
} from '../generated/acme/orders/v1/orders_pb.js';
import { UnusableArgumentsError, parseResponder } from './arguments.js';
import { exitAfterFlush } from './exit.js';
import { saidOfServing } from './refusal.js';
import { CAPACITY, DRAIN_TIMEOUT_MS, NOT_READY_PREFIX, READY } from './script.js';

const UNSERVED =
  'the matrix fixture serves only Orders/Create, Feed/Watch, Feed/Sync, Feed/Chat and Notices/Announce';

function say(line: string): void {
  process.stdout.write(`${line}\n`);
}

/** An item of the matrix: its order id is the name of the SDK that wrote it. */
function eventOf(status: string): OrderEvent {
  return create(OrderEventSchema, { orderId: SDK_NAME, status });
}

function unserved(): never {
  throw new Error(UNSERVED);
}

/** The responder of the matrix: every answer carries the name of the SDK that wrote it. */
class Matrix implements OrdersHandler, NoticesHandler, FeedHandler {
  create(_ctx: unknown, request: CreateOrderRequest): Promise<CreateOrderResponse> {
    return Promise.resolve(
      create(CreateOrderResponseSchema, { orderId: `${request.orderId}@${SDK_NAME}` }),
    );
  }

  amend = unserved;
  restock = unserved;
  cancel = unserved;
  reserve = unserved;
  track = unserved;
  move = unserved;
  confirm = unserved;

  announce(_ctx: unknown, request: Total): Promise<Total> {
    return Promise.resolve(create(TotalSchema, { value: request.value + 1 }));
  }

  async watch(_ctx: unknown, request: CancelOrderRequest, out: Sender<OrderEvent>): Promise<void> {
    const count = Number(request.orderId);
    if (!Number.isInteger(count) || count < 0) {
      return unserved();
    }
    for (let index = 0; index < count; index += 1) {
      await out.send(eventOf(String(index)));
    }
  }

  async sync(_ctx: unknown, items: Incoming<OrderEvent>): Promise<Digest> {
    let events = 0;
    const iterator = items[Symbol.asyncIterator]();
    while (!(await iterator.next()).done) {
      events += 1;
    }
    return create(DigestSchema, { events });
  }

  async chat(_ctx: unknown, items: Incoming<OrderEvent>, out: Sender<OrderEvent>): Promise<void> {
    for await (const item of items) {
      await out.send(eventOf(item.status.toUpperCase()));
    }
  }
}

async function serve(arguments_: ReturnType<typeof parseResponder>): Promise<void> {
  const handled = new Matrix();
  const handlers = ordersHandlers(handled).and(noticesHandlers(handled)).and(feedHandlers(handled));
  const client = await connect({
    endpoint: Endpoint.parse(arguments_.endpoint),
    auth: 'client_secret',
    clientId: ClientId.parse(arguments_.clientId),
    clientSecret: ClientSecret.of(arguments_.secret),
  });
  const serving = client
    .serve(handlers)
    .only([Orders.CREATE, Notices.ANNOUNCE, Feed.WATCH, Feed.SYNC, Feed.CHAT])
    .group(arguments_.group)
    .capacity(CAPACITY)
    .drainTimeoutMs(DRAIN_TIMEOUT_MS);
  const ready = serving.ready();
  const stopping = new AbortController();
  process.once('SIGTERM', () => {
    stopping.abort();
  });
  const announcing = ready.wait().then(
    () => {
      say(READY);
    },
    (notReady: unknown) => {
      say(`${NOT_READY_PREFIX}${saidOfServing(notReady)}`);
    },
  );
  try {
    await serving.runUntil(stopping.signal);
  } finally {
    await announcing;
  }
}

async function main(): Promise<number> {
  let arguments_;
  try {
    arguments_ = parseResponder(process.argv.slice(2));
  } catch (unusable) {
    if (unusable instanceof UnusableArgumentsError) {
      process.stderr.write(`${unusable.message}\n`);
      return 1;
    }
    throw unusable;
  }
  try {
    await serve(arguments_);
  } catch (failure) {
    process.stderr.write(`${saidOfServing(failure)}\n`);
    return 1;
  }
  return 0;
}

await exitAfterFlush(await main());
