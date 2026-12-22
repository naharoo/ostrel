/**
 * The caller fixture of the TypeScript SDK in the cross-language matrix: one exchange per run, its transcript on
 * standard output.
 *
 * `--endpoint <url> --client-id <id> --secret <secret> --exchange <name>`.
 */
import { create } from '@bufbuild/protobuf';
import {
  ClientId,
  ClientSecret,
  Endpoint,
  OstrelCallError,
  connect,
  type CallFailure,
  type Ostrel,
  type Result,
} from '@naharoo/ostrel-sdk';

import {
  FeedClient,
  NoticesClient,
  OrdersClient,
} from '../generated/acme/orders/v1/orders_ostrel.js';
import {
  CancelOrderRequestSchema,
  CreateOrderRequestSchema,
  OrderEventSchema,
  TotalSchema,
} from '../generated/acme/orders/v1/orders_pb.js';
import { UnusableArgumentsError, parseCaller } from './arguments.js';
import { exitAfterFlush } from './exit.js';
import { saidOfCall } from './refusal.js';
import {
  ANNOUNCED,
  CALL_TIMEOUT_MS,
  CHATTED,
  END,
  FAILED_PREFIX,
  ORDER_ID,
  QUANTITY,
  SENT_ITEMS,
  SKU,
  WATCHED_ITEMS,
  type Exchange,
} from './script.js';

const CALL = { timeoutMs: CALL_TIMEOUT_MS } as const;

function say(line: string): void {
  process.stdout.write(`${line}\n`);
}

function sent(status: string): ReturnType<typeof create<typeof OrderEventSchema>> {
  return create(OrderEventSchema, { orderId: 'up', status });
}

function valueOf<T>(result: Result<T, unknown>): T {
  if (!result.ok) {
    throw new OstrelCallError(result.failure);
  }
  return result.value;
}

function failureOf(failure: CallFailure<unknown>): never {
  throw new OstrelCallError(failure);
}

async function requestResponse(client: Ostrel): Promise<void> {
  const answered = await new OrdersClient(client).create(
    create(CreateOrderRequestSchema, { orderId: ORDER_ID, sku: SKU, quantity: QUANTITY }),
    { ...CALL, throwOnError: true },
  );
  say(`response ${answered.orderId}`);
}

async function requestStream(client: Ostrel): Promise<void> {
  const watched = new FeedClient(client).watch(
    create(CancelOrderRequestSchema, { orderId: String(WATCHED_ITEMS) }),
    CALL,
  );
  for await (const item of watched) {
    say(`item ${item.orderId} ${item.status}`);
  }
  valueOf(await watched.result());
  say(END);
}

async function streamRequest(client: Ostrel): Promise<void> {
  const items = new FeedClient(client).sync(CALL);
  for (let number = 0; number < SENT_ITEMS; number += 1) {
    await items.send(sent(String(number)));
  }
  await items.close();
  const digest = valueOf(await items.result());
  say(`digest ${String(digest.events)}`);
}

async function channel(client: Ostrel): Promise<void> {
  const items = new FeedClient(client).chat(CALL);
  for (const status of CHATTED) {
    await items.send(sent(status));
  }
  await items.close();
  for await (const answer of items) {
    say(`item ${answer.orderId} ${answer.status}`);
  }
  valueOf(await items.result());
  say(END);
}

async function broadcast(client: Ostrel): Promise<void> {
  const branches = await new NoticesClient(client).announceBranches(
    create(TotalSchema, { value: ANNOUNCED }),
    CALL,
  );
  const answered: { group: string; value: number }[] = [];
  for await (const branch of branches) {
    if (!branch.ok) {
      failureOf(branch.failure);
    }
    answered.push({ group: branch.responder, value: branch.value.value });
  }
  answered.sort((left, right) =>
    left.group < right.group ? -1 : left.group > right.group ? 1 : 0,
  );
  for (const { group, value } of answered) {
    say(`branch ${group} ${String(value)}`);
  }
  say(END);
}

const EXCHANGE_OF: Readonly<Record<Exchange, (client: Ostrel) => Promise<void>>> = {
  'request-response': requestResponse,
  'request-stream': requestStream,
  'stream-request': streamRequest,
  channel,
  broadcast,
};

async function main(): Promise<number> {
  let arguments_;
  try {
    arguments_ = parseCaller(process.argv.slice(2));
  } catch (unusable) {
    if (unusable instanceof UnusableArgumentsError) {
      process.stderr.write(`${unusable.message}\n`);
      return 1;
    }
    throw unusable;
  }
  try {
    const client = await connect({
      endpoint: Endpoint.parse(arguments_.endpoint),
      auth: 'client_secret',
      clientId: ClientId.parse(arguments_.clientId),
      clientSecret: ClientSecret.of(arguments_.secret),
    });
    await EXCHANGE_OF[arguments_.exchange](client);
  } catch (failure) {
    say(`${FAILED_PREFIX}${saidOfCall(failure)}`);
    return 1;
  }
  return 0;
}

await exitAfterFlush(await main());
