package io.github.naharoo.ostrel.fixtures;

import acme.orders.v1.OrdersOuterClass.Acknowledgement;
import acme.orders.v1.OrdersOuterClass.CancelOrderRequest;
import acme.orders.v1.OrdersOuterClass.CreateOrderRequest;
import acme.orders.v1.OrdersOuterClass.CreateOrderResponse;
import acme.orders.v1.OrdersOuterClass.Digest;
import acme.orders.v1.OrdersOuterClass.OrderEvent;
import acme.orders.v1.OrdersOuterClass.ReserveRequest;
import acme.orders.v1.OrdersOuterClass.Total;
import acme.orders.v1.OrdersOuterClass.TrackRequest;
import io.acme.orders.Feed;
import io.acme.orders.Notices;
import io.acme.orders.Orders;
import io.github.naharoo.ostrel.sdk.ClientId;
import io.github.naharoo.ostrel.sdk.ClientSecret;
import io.github.naharoo.ostrel.sdk.Config;
import io.github.naharoo.ostrel.sdk.Credentials.ClientSecretCredentials;
import io.github.naharoo.ostrel.sdk.Ctx;
import io.github.naharoo.ostrel.sdk.Endpoint;
import io.github.naharoo.ostrel.sdk.HandlerException;
import io.github.naharoo.ostrel.sdk.Handlers;
import io.github.naharoo.ostrel.sdk.Incoming;
import io.github.naharoo.ostrel.sdk.Ostrel;
import io.github.naharoo.ostrel.sdk.Responder;
import io.github.naharoo.ostrel.sdk.SdkName;
import io.github.naharoo.ostrel.sdk.Sender;
import java.util.List;
import java.util.Locale;
import java.util.concurrent.CompletionException;
import java.util.concurrent.ExecutionException;

/**
 * The responder fixture of the Java SDK in the cross-language matrix: the five ops of the example
 * contract, answered as the matrix scripts them, each answer carrying this SDK's name.
 *
 * <p>{@code --endpoint <url> --client-id <id> --secret <secret> --group <name>}. It prints {@code
 * ready} once the node holds every registration, or {@code not ready: <reason>}, and nothing else;
 * it drains and exits on {@code SIGTERM}.
 */
public final class ResponderFixture {
  private static final String UNSERVED =
      "the matrix fixture serves only Orders/Create, Feed/Watch, Feed/Sync, Feed/Chat and"
          + " Notices/Announce";

  private ResponderFixture() {}

  /** The responder of the matrix: every answer carries the name of the SDK that wrote it. */
  private static final class Matrix implements Orders.Handler, Notices.Handler, Feed.Handler {
    private static OrderEvent event(String status) {
      return OrderEvent.newBuilder().setOrderId(SdkName.VALUE).setStatus(status).build();
    }

    private static HandlerException unserved() {
      return HandlerException.undeclared(UNSERVED);
    }

    @Override
    public Handlers handlers() {
      return Orders.Handler.super
          .handlers()
          .and(Notices.Handler.super.handlers())
          .and(Feed.Handler.super.handlers());
    }

    @Override
    public CreateOrderResponse create(Ctx ctx, CreateOrderRequest request) {
      return CreateOrderResponse.newBuilder()
          .setOrderId(request.getOrderId() + "@" + SdkName.VALUE)
          .build();
    }

    @Override
    public CreateOrderResponse amend(Ctx ctx, CreateOrderRequest request) throws HandlerException {
      throw unserved();
    }

    @Override
    public CreateOrderResponse restock(Ctx ctx, CreateOrderRequest request)
        throws HandlerException {
      throw unserved();
    }

    @Override
    public Acknowledgement cancel(Ctx ctx, CancelOrderRequest request) throws HandlerException {
      throw unserved();
    }

    @Override
    public Acknowledgement reserve(Ctx ctx, ReserveRequest request) throws HandlerException {
      throw unserved();
    }

    @Override
    public Acknowledgement track(Ctx ctx, TrackRequest request) throws HandlerException {
      throw unserved();
    }

    @Override
    public Acknowledgement move(Ctx ctx, CancelOrderRequest request) throws HandlerException {
      throw unserved();
    }

    @Override
    public Total announce(Ctx ctx, Total request) {
      return Total.newBuilder().setValue(request.getValue() + 1).build();
    }

    @Override
    public Total confirm(Ctx ctx, Total request) throws HandlerException {
      throw unserved();
    }

    @Override
    public void watch(Ctx ctx, CancelOrderRequest request, Sender<OrderEvent> out)
        throws HandlerException {
      int count;
      try {
        count = Integer.parseInt(request.getOrderId());
      } catch (NumberFormatException unparsable) {
        throw unserved();
      }
      for (int index = 0; index < count; index++) {
        out.send(event(String.valueOf(index)));
      }
    }

    @Override
    public Digest sync(Ctx ctx, Incoming<OrderEvent> items) {
      int events = 0;
      while (items.hasNext()) {
        items.next();
        events++;
      }
      return Digest.newBuilder().setEvents(events).build();
    }

    @Override
    public void chat(Ctx ctx, Incoming<OrderEvent> items, Sender<OrderEvent> out) {
      while (items.hasNext()) {
        out.send(event(items.next().getStatus().toUpperCase(Locale.ROOT)));
      }
    }
  }

  private static void say(String line) {
    System.out.println(line);
    System.out.flush();
  }

  /**
   * Serves until told to stop.
   *
   * @param args the command line
   */
  public static void main(String[] args) {
    Arguments.Responder arguments;
    try {
      arguments = Arguments.Responder.parse(List.of(args));
    } catch (Arguments.Unusable unusable) {
      System.err.println(unusable.getMessage());
      System.exit(1);
      return;
    }
    int code;
    try (Ostrel client =
        Ostrel.connect(
            Config.of(
                Endpoint.parse(arguments.endpoint()),
                new ClientSecretCredentials(
                    ClientId.parse(arguments.clientId()), ClientSecret.of(arguments.secret()))))) {
      Responder responder =
          client
              .serve(new Matrix().handlers())
              .only(Orders.CREATE, Notices.ANNOUNCE, Feed.WATCH, Feed.SYNC, Feed.CHAT)
              .group(arguments.group())
              .capacity(Script.CAPACITY)
              .drainTimeout(Script.DRAIN_TIMEOUT)
              .start();
      Runtime.getRuntime().addShutdownHook(stopping(responder));
      code = announceAndServe(responder);
    } catch (RuntimeException failure) {
      System.err.println(Refusal.ofServing(failure));
      code = 1;
    }
    System.out.flush();
    System.exit(code);
  }

  private static int announceAndServe(Responder responder) {
    try {
      responder.ready().get();
    } catch (ExecutionException notReady) {
      say(Script.NOT_READY_PREFIX + Refusal.ofServing(notReady.getCause()));
      return 1;
    } catch (InterruptedException interrupted) {
      Thread.currentThread().interrupt();
      return 1;
    }
    say(Script.READY);
    try {
      responder.ended().get();
    } catch (ExecutionException failed) {
      System.err.println(Refusal.ofServing(failed.getCause()));
      return 1;
    } catch (InterruptedException interrupted) {
      Thread.currentThread().interrupt();
      return 1;
    }
    return 0;
  }

  /**
   * The stop a responder fixture waits for, which is the first {@code SIGTERM} it is sent: it
   * drains, and then ends the process with the status of a responder that was asked to stop, which
   * the runtime's own handling of the signal would not give.
   */
  private static Thread stopping(Responder responder) {
    return new Thread(
        () -> {
          responder.shutdown();
          try {
            responder.ended().join();
          } catch (CompletionException failed) {
            System.err.println(Refusal.ofServing(failed.getCause()));
            Runtime.getRuntime().halt(1);
          }
          System.out.flush();
          Runtime.getRuntime().halt(0);
        },
        "ostrel-fixture-stop");
  }
}
