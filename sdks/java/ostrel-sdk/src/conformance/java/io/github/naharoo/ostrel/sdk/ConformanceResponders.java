package io.github.naharoo.ostrel.sdk;

import com.google.protobuf.ByteString;
import io.acme.orders.AcmeOrdersV1Descriptor;
import java.nio.charset.StandardCharsets;
import java.time.Duration;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Optional;
import java.util.concurrent.CancellationException;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.TimeUnit;

/**
 * The responders a scenario starts, the handlers they serve, what those handlers saw and the gates
 * they wait at.
 */
final class ConformanceResponders {
  /** A responder that was started, or the reason it could not be. */
  private record Serving(Responder responder, ServeException failed) {}

  private static final Duration REPORTS_BOUND = Duration.ofSeconds(25);

  private final Object monitor = new Object();
  private final List<Object> reports = new ArrayList<>();
  private final List<String> released = new ArrayList<>();
  private final Map<String, Serving> serving = new ConcurrentHashMap<>();

  void report(Map<String, Object> report) {
    synchronized (monitor) {
      reports.add(report);
      monitor.notifyAll();
    }
  }

  /** Opens the gate of that name, which stays open. */
  Object release(String gate) {
    synchronized (monitor) {
      released.add(gate);
      monitor.notifyAll();
    }
    return Map.of("released", true);
  }

  /** Waits until the gate was opened. */
  void passed(String gate) throws InterruptedException {
    synchronized (monitor) {
      while (!released.contains(gate)) {
        monitor.wait();
      }
    }
  }

  /** All the reports once at least {@code count} were made. */
  Object reports(int count) throws InterruptedException {
    long deadline = System.nanoTime() + REPORTS_BOUND.toNanos();
    synchronized (monitor) {
      while (reports.size() < count) {
        long left = deadline - System.nanoTime();
        if (left <= 0) {
          throw ConformanceDriver.refused(
              "reports",
              "waited "
                  + REPORTS_BOUND.toSeconds()
                  + "s for "
                  + count
                  + " reports, "
                  + reports.size()
                  + " were made");
        }
        TimeUnit.NANOSECONDS.timedWait(monitor, left);
      }
      return Map.of("reports", List.copyOf(reports));
    }
  }

  Object serve(Ostrel client, Map<String, Object> command) throws ConformanceDriver.Refused {
    String name = ConformanceDriver.text(command, "as");
    Serve serve;
    try {
      serve = client.serve(handlers(ConformanceDriver.strings(command, "ops")));
      settings(serve, command);
      if (command.get("labels") instanceof Map<?, ?> labels) {
        for (Map.Entry<?, ?> label : labels.entrySet()) {
          serve.label(String.valueOf(label.getKey()), String.valueOf(label.getValue()));
        }
      }
      if (command.get("and") instanceof List<?> more) {
        for (Object registration : more) {
          if (!(registration instanceof Map<?, ?> declared)) {
            throw ConformanceDriver.refused("argument", "`and` is a list of objects");
          }
          @SuppressWarnings("unchecked")
          Map<String, Object> next = (Map<String, Object>) declared;
          serve.andServe(handlers(ConformanceDriver.strings(next, "ops")));
          settings(serve, next);
        }
      }
    } catch (HandlersException unbuilt) {
      throw ConformanceDriver.refused("handlers", unbuilt.getMessage());
    }
    Serving started;
    try {
      started = new Serving(serve.start(), null);
    } catch (ServeException failed) {
      started = new Serving(null, failed);
    }
    serving.put(name, started);
    return Map.of("serving", true);
  }

  private static void settings(Serve serve, Map<String, Object> command) {
    if (command.get("group") instanceof String group) {
      serve.group(group);
    }
    if (command.get("capacity") instanceof Number capacity) {
      serve.capacity(capacity.intValue());
    }
    if (command.get("drain_timeout_ms") instanceof Number millis) {
      serve.drainTimeout(Duration.ofMillis(millis.longValue()));
    }
  }

  private Handlers handlers(List<String> ops) {
    HandlerEntry[] entries = ops.stream().map(this::entryOf).toArray(HandlerEntry[]::new);
    return Handlers.forContract(
        AcmeOrdersV1Descriptor.CONTENT_HASH, AcmeOrdersV1Descriptor.descriptorSet(), entries);
  }

  private HandlerEntry entryOf(String op) {
    return switch (op) {
      case "acme.orders.v1.Feed/Watch" ->
          HandlerEntry.rawStreaming(op, Op.Pattern.REQUEST_STREAM, this::watching);
      case "acme.orders.v1.Feed/Sync" ->
          HandlerEntry.rawStreaming(op, Op.Pattern.STREAM_REQUEST, this::syncing);
      case "acme.orders.v1.Feed/Chat" ->
          HandlerEntry.rawStreaming(op, Op.Pattern.CHANNEL, this::chatting);
      default -> HandlerEntry.rawUnary(op, this::scripted);
    };
  }

  private static String utf8(byte[] bytes) {
    return new String(bytes, StandardCharsets.UTF_8);
  }

  private static byte[] bytes(String text) {
    return text.getBytes(StandardCharsets.UTF_8);
  }

  private static Map<String, Object> identity(Identity identity) {
    Map<String, Object> attributes = new LinkedHashMap<>();
    identity
        .attributes()
        .ifPresent(
            each -> each.asMap().forEach((name, value) -> attributes.put(name, attribute(value))));
    Map<String, Object> described = new LinkedHashMap<>();
    described.put("id", identity.id());
    described.put("labels", identity.labels());
    described.put("attributes", attributes);
    return described;
  }

  private static Map<String, Object> attribute(AttributeValue value) {
    return switch (value) {
      case AttributeValue.Bool bool -> Map.of("type", "bool", "value", bool.value());
      case AttributeValue.Int number ->
          Map.of("type", "int", "value", Long.toString(number.value()));
      case AttributeValue.Text text -> Map.of("type", "string", "value", text.value());
      case AttributeValue.TextList list -> Map.of("type", "string_list", "value", list.values());
    };
  }

  private static Map<String, Object> trace(Ctx ctx) {
    Map<String, Object> seen = new LinkedHashMap<>();
    seen.put("trace_id", ctx.trace().traceId().orElse(null));
    seen.put("baggage", ctx.trace().baggage());
    return seen;
  }

  private static Map<String, Object> why(Cancelled cancelled) {
    Map<String, Object> why = new LinkedHashMap<>();
    switch (cancelled) {
      case Cancelled.Requested requested -> {
        why.put("why", "requested");
        why.put("reason", requested.reason());
      }
      case Cancelled.DeadlinePassed deadline -> why.put("why", "deadline_passed");
      case Cancelled.Gone gone -> why.put("why", "gone");
      case Cancelled.DrainTimeout drain -> why.put("why", "drain_timeout");
      case Cancelled.StreamEnded ended -> {
        why.put("why", "stream_ended");
        why.put("code", ended.code().name());
        why.put("detail_code", ended.detailCode());
      }
      case Cancelled.SessionLost lost -> why.put("why", "session_lost");
    }
    return why;
  }

  private void stopped(Ctx ctx, Cancelled cancelled) {
    Map<String, Object> report = new LinkedHashMap<>();
    report.put("call_id", ctx.callId());
    report.putAll(why(cancelled));
    report(Map.of("cancelled", report));
  }

  /** Waits for the gate or for the handler to be stopped, and says which. */
  private byte[] gated(Ctx ctx, String gate) throws HandlerException {
    CompletableFuture<Void> opened = new CompletableFuture<>();
    Thread watcher =
        Thread.ofVirtual()
            .start(() -> {
              try {
                passed(gate);
                opened.complete(null);
              } catch (InterruptedException interrupted) {
                Thread.currentThread().interrupt();
              }
            });
    CompletableFuture<Cancelled> told = new CompletableFuture<>();
    Thread asker =
        Thread.ofVirtual()
            .start(() -> {
              try {
                told.complete(ctx.awaitCancelled());
              } catch (CancellationException interrupted) {
                Thread.currentThread().interrupt();
              }
            });
    try {
      CompletableFuture.anyOf(opened, told).join();
      if (opened.isDone()) {
        return bytes("released:" + gate);
      }
      stopped(ctx, told.join());
      throw ctx.cancelledError();
    } finally {
      watcher.interrupt();
      asker.interrupt();
    }
  }

  private byte[] scripted(Ctx ctx, byte[] request) throws HandlerException {
    String text = utf8(request);
    Map<String, Object> started = new LinkedHashMap<>();
    started.put("call_id", ctx.callId());
    started.put("attempt", Integer.toString(ctx.attempt()));
    started.put("key", ctx.idempotencyKey().orElse(null));
    started.put("request", text);
    started.put("request_type", ctx.requestType());
    started.put("response_type", ctx.responseType());
    started.put("declared_errors", ctx.declaredErrors());
    started.put("tenant", ctx.tenant());
    started.put("client", identity(ctx.client()));
    started.put("user", ctx.user().map(ConformanceResponders::identity).orElse(null));
    started.put("metadata", ctx.metadata());
    started.put("forwarded_token", ctx.forwardedToken().map(ForwardedToken::expose).orElse(null));
    started.put("trace", trace(ctx));
    report(Map.of("started", started));
    String[] parts = text.split(":", 3);
    String verb = parts[0];
    if (verb.equals("gate") && parts.length >= 2) {
      return gated(ctx, parts[1]);
    }
    if (verb.equals("cancel")) {
      stopped(ctx, ctx.awaitCancelled());
      throw ctx.cancelledError();
    }
    if (verb.equals("cancelled_now")) {
      throw ctx.cancelledError();
    }
    if (verb.equals("reporting") && parts.length == 3) {
      progress(ctx, parts[1], "working");
      return gated(ctx, parts[2]);
    }
    if (verb.equals("app_error") && parts.length >= 2) {
      throw HandlerException.declared(
              new ScriptedError(parts[1], bytes(parts.length > 2 ? parts[2] : "")))
          .retryable();
    }
    if (verb.equals("fail")) {
      throw HandlerException.undeclared("the secret the handler knew");
    }
    if (verb.equals("progress") && parts.length >= 2) {
      progress(ctx, parts[1], parts.length > 2 ? parts[2] : "");
      return bytes("progressed");
    }
    if (verb.equals("panic")) {
      throw new IllegalStateException("the secret the handler knew");
    }
    return request;
  }

  /** A declared error of a type the script names, whose payload is the text it gives. */
  private static final class ScriptedError implements DeclaredReply {
    private final String name;
    private final byte[] payload;

    ScriptedError(String name, byte[] payload) {
      this.name = name;
      this.payload = payload.clone();
    }

    @Override
    public String typeName() {
      return name;
    }

    @Override
    public byte[] payload() {
      return payload.clone();
    }
  }

  private static void progress(Ctx ctx, String percent, String message) {
    try {
      ctx.progress(Integer.parseInt(percent), message);
    } catch (NumberFormatException notAPercent) {
      ctx.progress(message);
    }
  }

  private byte[] watching(Ctx ctx, ByteString request, ItemSource incoming, ItemSink outgoing)
      throws HandlerException {
    String text = request.toStringUtf8();
    report(Map.of("started", Map.of("call_id", ctx.callId(), "request", text)));
    for (String item : text.split(",", -1)) {
      if (item.isEmpty()) {
        continue;
      }
      try {
        outgoing.send(ByteString.copyFromUtf8(item));
      } catch (SendException failed) {
        report(Map.of("send_failed", String.valueOf(failed.getMessage())));
        throw ctx.cancelledError();
      }
    }
    return new byte[0];
  }

  private byte[] syncing(Ctx ctx, ByteString request, ItemSource incoming, ItemSink outgoing)
      throws HandlerException {
    report(Map.of("started", Map.of("call_id", ctx.callId())));
    List<String> items = new ArrayList<>();
    try {
      for (Optional<ByteString> next = incoming.next(); next.isPresent(); next = incoming.next()) {
        items.add(next.get().toStringUtf8());
      }
    } catch (IncomingException failed) {
      incomingFailed(failed);
      throw ctx.cancelledError();
    }
    report(Map.of("items", List.copyOf(items)));
    return bytes(String.join(",", items));
  }

  private byte[] chatting(Ctx ctx, ByteString request, ItemSource incoming, ItemSink outgoing)
      throws HandlerException {
    report(Map.of("started", Map.of("call_id", ctx.callId())));
    try {
      outgoing.send(ByteString.copyFromUtf8("hi"));
    } catch (SendException failed) {
      report(Map.of("send_failed", String.valueOf(failed.getMessage())));
      throw ctx.cancelledError();
    }
    try {
      Optional<ByteString> next = incoming.next();
      while (next.isPresent()) {
        next = incoming.next();
      }
    } catch (IncomingException failed) {
      incomingFailed(failed);
      throw ctx.cancelledError();
    }
    return new byte[0];
  }

  private void incomingFailed(IncomingException failed) {
    if (failed.kind() == IncomingException.Kind.STOPPED && failed.cancelled().isPresent()) {
      report(Map.of("incoming_stopped", why(failed.cancelled().get())));
    } else {
      report(Map.of("incoming_failed", String.valueOf(failed.getMessage())));
    }
  }

  private Serving serving(Map<String, Object> command, String key)
      throws ConformanceDriver.Refused {
    Serving found = serving.get(ConformanceDriver.text(command, key));
    if (found == null) {
      throw ConformanceDriver.refused("argument", "no such responder");
    }
    return found;
  }

  private static ConformanceDriver.Refused ended(Throwable cause) {
    Map<String, Object> body =
        ConformanceDriver.problem("serve", String.valueOf(cause.getMessage()));
    if (cause instanceof ServeException refusal) {
      refusal.rejectReason().ifPresent(reason -> body.put("reject_reason", reason.name()));
    }
    return new ConformanceDriver.Refused(body);
  }

  private static void await(CompletableFuture<Void> future) throws ConformanceDriver.Refused {
    try {
      future.get();
    } catch (ExecutionException failed) {
      throw ended(failed.getCause());
    } catch (InterruptedException interrupted) {
      Thread.currentThread().interrupt();
      throw ConformanceDriver.refused("serve", "interrupted");
    }
  }

  Object ready(Map<String, Object> command) throws ConformanceDriver.Refused {
    Serving serving = serving(command, "serve");
    if (serving.failed() != null) {
      throw ended(serving.failed());
    }
    await(serving.responder().ready());
    return Map.of("ready", true);
  }

  Object shutdown(Map<String, Object> command) throws ConformanceDriver.Refused {
    Serving serving = serving(command, "serve");
    if (serving.failed() != null) {
      throw ended(serving.failed());
    }
    serving.responder().shutdown();
    await(serving.responder().ended());
    return Map.of("ended", true);
  }

  Object served(Map<String, Object> command) throws ConformanceDriver.Refused {
    Serving serving = serving(command, "serve");
    if (serving.failed() != null) {
      throw ended(serving.failed());
    }
    await(serving.responder().ended());
    return Map.of("ended", true);
  }
}
