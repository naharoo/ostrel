package io.github.naharoo.ostrel.fixtures;

import acme.orders.v1.OrdersOuterClass.CancelOrderRequest;
import acme.orders.v1.OrdersOuterClass.CreateOrderRequest;
import acme.orders.v1.OrdersOuterClass.Digest;
import acme.orders.v1.OrdersOuterClass.OrderEvent;
import acme.orders.v1.OrdersOuterClass.Total;
import io.acme.orders.Feed;
import io.acme.orders.Notices;
import io.acme.orders.Orders;
import io.github.naharoo.ostrel.sdk.BidiStream;
import io.github.naharoo.ostrel.sdk.Branch;
import io.github.naharoo.ostrel.sdk.Branches;
import io.github.naharoo.ostrel.sdk.CallOptions;
import io.github.naharoo.ostrel.sdk.ClientId;
import io.github.naharoo.ostrel.sdk.ClientSecret;
import io.github.naharoo.ostrel.sdk.ClientStream;
import io.github.naharoo.ostrel.sdk.Config;
import io.github.naharoo.ostrel.sdk.Credentials.ClientSecretCredentials;
import io.github.naharoo.ostrel.sdk.Endpoint;
import io.github.naharoo.ostrel.sdk.Ostrel;
import io.github.naharoo.ostrel.sdk.ServerStream;
import java.util.ArrayList;
import java.util.Comparator;
import java.util.List;
import java.util.Optional;

/**
 * The caller fixture of the Java SDK in the cross-language matrix: one exchange per run, its
 * transcript on standard output.
 *
 * <p>{@code --endpoint <url> --client-id <id> --secret <secret> --exchange <name>}.
 */
public final class CallerFixture {
  private static final CallOptions CALL =
      CallOptions.builder().timeout(Script.CALL_TIMEOUT).build();

  private CallerFixture() {}

  /**
   * Performs the exchange the arguments name.
   *
   * @param args the command line
   */
  public static void main(String[] args) {
    Arguments.Caller arguments;
    try {
      arguments = Arguments.Caller.parse(List.of(args));
    } catch (Arguments.Unusable unusable) {
      System.err.println(unusable.getMessage());
      System.exit(1);
      return;
    }
    int code = 0;
    try (Ostrel client =
        Ostrel.connect(
            Config.of(
                Endpoint.parse(arguments.endpoint()),
                new ClientSecretCredentials(
                    ClientId.parse(arguments.clientId()), ClientSecret.of(arguments.secret()))))) {
      exchange(client, arguments.exchange());
    } catch (RuntimeException failure) {
      say(Script.FAILED_PREFIX + Refusal.ofCall(failure));
      code = 1;
    }
    System.out.flush();
    System.exit(code);
  }

  private static void say(String line) {
    System.out.println(line);
    System.out.flush();
  }

  private static OrderEvent sent(String status) {
    return OrderEvent.newBuilder().setOrderId("up").setStatus(status).build();
  }

  private static void exchange(Ostrel client, String name) {
    switch (name) {
      case Script.REQUEST_RESPONSE -> requestResponse(client);
      case Script.REQUEST_STREAM -> requestStream(client);
      case Script.STREAM_REQUEST -> streamRequest(client);
      case Script.CHANNEL -> channel(client);
      case Script.BROADCAST -> broadcast(client);
      default -> throw new IllegalArgumentException(name);
    }
  }

  private static void requestResponse(Ostrel client) {
    var answered =
        new Orders.Client(client)
            .create(
                CreateOrderRequest.newBuilder()
                    .setOrderId(Script.ORDER_ID)
                    .setSku(Script.SKU)
                    .setQuantity(Script.QUANTITY)
                    .build(),
                CALL);
    say("response " + answered.getOrderId());
  }

  private static void requestStream(Ostrel client) {
    try (ServerStream<OrderEvent> events =
        new Feed.Client(client)
            .watch(
                CancelOrderRequest.newBuilder()
                    .setOrderId(String.valueOf(Script.WATCHED_ITEMS))
                    .build(),
                CALL)) {
      while (events.hasNext()) {
        OrderEvent item = events.next();
        say("item " + item.getOrderId() + " " + item.getStatus());
      }
    }
    say(Script.END);
  }

  private static void streamRequest(Ostrel client) {
    try (ClientStream<OrderEvent, Digest> items = new Feed.Client(client).sync(CALL)) {
      for (int number = 0; number < Script.SENT_ITEMS; number++) {
        items.send(sent(String.valueOf(number)));
      }
      items.halfClose();
      say("digest " + items.response().getEvents());
    }
  }

  private static void channel(Ostrel client) {
    try (BidiStream<OrderEvent, OrderEvent> items = new Feed.Client(client).chat(CALL)) {
      for (String status : Script.CHATTED) {
        items.send(sent(status));
      }
      items.halfClose();
      while (items.hasNext()) {
        OrderEvent answer = items.next();
        say("item " + answer.getOrderId() + " " + answer.getStatus());
      }
    }
    say(Script.END);
  }

  private record Answered(String group, int value) {}

  private static void broadcast(Ostrel client) {
    Branches<Total> branches =
        new Notices.Client(client)
            .announceBranches(Total.newBuilder().setValue(Script.ANNOUNCED).build(), CALL);
    List<Answered> answered = new ArrayList<>();
    for (Optional<Branch<Total>> next = branches.next(); next.isPresent(); next = branches.next()) {
      Branch<Total> branch = next.orElseThrow();
      answered.add(new Answered(branch.group(), branch.response().getValue()));
    }
    answered.sort(Comparator.comparing(Answered::group).thenComparingInt(Answered::value));
    for (Answered branch : answered) {
      say("branch " + branch.group() + " " + branch.value());
    }
    say(Script.END);
  }
}
