// Written against the generated stub and the surface in `surface/index.d.ts`. Every line is contextually typed
// by the stub: nothing is cast, and each `@ts-expect-error` must be an error or `tsc` fails.
import { create } from "@bufbuild/protobuf";
import * as sdk from "@naharoo/ostrel-sdk";
import * as pb0 from "./orders_pb.js";
import { OrdersClient, type OrdersCreateError, type OrdersHandler } from "./orders_ostrel.js";

type Implemented = Pick<OrdersHandler, "create" | "cancel">;

export const handler: Implemented = {
  async create(_ctx, request) {
    if (request.sku === "") {
      const declared: OrdersCreateError = {
        type: "InsufficientStock",
        error: create(pb0.InsufficientStockSchema, { sku: request.sku, available: 0 }),
      };
      return sdk.declared(declared, { message: "none left", retryable: false });
    }
    return create(pb0.CreateOrderResponseSchema, { orderId: request.orderId });
  },
  async cancel(_ctx, _request) {
    return create(pb0.AcknowledgementSchema, {});
  },
};

// @ts-expect-error a handler cannot answer an error its op does not declare
export const wrong: Pick<OrdersHandler, "create"> = { async create() { return sdk.declared({ type: "Nope" as const }); } };

export async function caller(ostrel: sdk.Ostrel): Promise<void> {
  const orders = new OrdersClient(ostrel);
  const request = create(pb0.CreateOrderRequestSchema, { orderId: "a" });

  const outcome = await orders.create(request);
  if (!outcome.ok && outcome.failure.kind === "declared") {
    switch (outcome.failure.error.type) {
      case "InsufficientStock":
      case "OrderAlreadyExists":
        break;
    }
  }
  if (!outcome.ok && outcome.failure.kind === "ostrel") {
    const code: string = outcome.failure.code;
    const reason: string | undefined = outcome.failure.rejectReason;
    void [code, reason, outcome.failure.attempts, outcome.failure.retryAfterMs, outcome.failure.detailCode];
  }

  const thrown: pb0.CreateOrderResponse = await orders.create(request, { throwOnError: true });
  void thrown;

  const kept = { throwOnError: true } as const;
  const keptValue: pb0.CreateOrderResponse = await orders.create(request, kept);
  void keptValue;

  const widened = { throwOnError: true };
  const eitherWay: pb0.CreateOrderResponse | sdk.Result<pb0.CreateOrderResponse, OrdersCreateError> =
    await orders.create(request, widened);
  void eitherWay;

  // @ts-expect-error a widened `throwOnError` may throw, so it is not the `Result` alone
  const resultOnly: sdk.Result<pb0.CreateOrderResponse, OrdersCreateError> = await orders.create(request, widened);
  void resultOnly;

  const started = await orders.startCreate(request, {
    throwOnError: true,
    idempotencyKey: "k",
    targetGroup: "g",
    metadata: { a: "b" },
    onProgress: (report) => void report.message,
  });
  const finished: pb0.CreateOrderResponse = await started.result();
  void finished;
  await started.cancel("because");
  await started.detach();

  const joined = await orders.attachCreate("id", { throwOnError: true });
  if (joined.running) void joined.handle.callId;
  else void joined.outcome;
}

// @ts-expect-error a stub generated for another runtime range does not type-check. The range is one no release
// reaches, so a version bump (which rewrites the matched line below) can never turn it into the admitted one.
export const mismatched: sdk.RuntimeAdmits<"^9.9.9"> = true;
export const matched: sdk.RuntimeAdmits<"^0.2.1"> = true;
