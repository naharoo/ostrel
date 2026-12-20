package io.github.naharoo.ostrel.sdk;

import java.nio.charset.StandardCharsets;
import java.util.concurrent.BlockingQueue;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.ConcurrentMap;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;

/**
 * Handlers whose behaviour a test scripts by the request text: {@code gate:n} waits for the gate
 * {@code n}, {@code cancel} waits to be stopped, {@code fail} and {@code panic} end badly, {@code
 * progress:p:message} reports progress, anything else is echoed. Each says what it saw on a queue
 * the test reads with a bound.
 */
final class Behaviours {
  private final BlockingQueue<String> reports = new LinkedBlockingQueue<>();
  private final ConcurrentMap<String, CompletableFuture<Void>> gates = new ConcurrentHashMap<>();

  HandlerEntry entry(String id) {
    return HandlerEntry.rawUnary(id, this::run);
  }

  Handlers handlers(String... ids) {
    HandlerEntry[] entries = new HandlerEntry[ids.length];
    for (int index = 0; index < ids.length; index++) {
      entries[index] = entry(ids[index]);
    }
    return Handlers.forContract(HandlersTest.HASH, new byte[] {1, 2, 3}, entries);
  }

  private CompletableFuture<Void> gate(String name) {
    return gates.computeIfAbsent(name, ignored -> new CompletableFuture<>());
  }

  /** What a handler written in a test says, in the order of the others. */
  void say(String what) {
    reports.add(what);
  }

  /** Opens the gate of that name, which stays open. */
  void release(String name) {
    gate(name).complete(null);
  }

  /** The next thing a handler said, which must come within the failure bound. */
  String report() {
    try {
      String next = reports.poll(Background.FAILURE_BOUND_SECONDS, TimeUnit.SECONDS);
      if (next == null) {
        throw new AssertionError(
            "no handler said anything in " + Background.FAILURE_BOUND_SECONDS + "s");
      }
      return next;
    } catch (InterruptedException interrupted) {
      Thread.currentThread().interrupt();
      throw new AssertionError("interrupted while waiting for a handler", interrupted);
    }
  }

  /** Whether nothing more was said, read only after what was due has been read. */
  boolean quiet() {
    return reports.isEmpty();
  }

  private byte[] run(Ctx ctx, byte[] request) throws HandlerException {
    String text = new String(request, StandardCharsets.UTF_8);
    reports.add("started:" + text);
    String[] parts = text.split(":", 3);
    return switch (parts[0]) {
      case "gate" -> {
        waitAt(ctx, parts[1]);
        yield ("released:" + parts[1]).getBytes(StandardCharsets.UTF_8);
      }
      case "cancel" -> {
        Cancelled why = ctx.awaitCancelled();
        reports.add("cancelled:" + why.describe());
        throw ctx.cancelledError();
      }
      case "cancelled_now" -> throw ctx.cancelledError();
      case "app_error" ->
          throw HandlerException.declared(new Oops(parts.length > 2 ? parts[2] : "")).retryable();
      case "fail" -> throw HandlerException.undeclared("the secret the handler knew");
      case "panic" -> throw new IllegalStateException("the secret the handler knew");
      case "reporting" -> {
        ctx.progress(Integer.parseInt(parts[1]), "reporting");
        reports.add("reported:" + parts[1]);
        waitAt(ctx, parts[2]);
        yield "reported".getBytes(StandardCharsets.UTF_8);
      }
      case "steps" -> {
        String[] gates = parts[1].split(",", -1);
        ctx.progress(10, "one");
        reports.add("reported:10");
        waitAt(ctx, gates[0]);
        ctx.progress(20, "two");
        ctx.progress(30, "three");
        reports.add("reported:30");
        waitAt(ctx, gates[1]);
        yield "stepped".getBytes(StandardCharsets.UTF_8);
      }
      case "progress" -> {
        ctx.progress(Integer.parseInt(parts[1]), parts.length > 2 ? parts[2] : "");
        yield "progressed".getBytes(StandardCharsets.UTF_8);
      }
      default -> request;
    };
  }

  private void waitAt(Ctx ctx, String name) throws HandlerException {
    CompletableFuture<Void> gate = gate(name);
    CompletableFuture<Cancelled> stopped =
        CompletableFuture.supplyAsync(ctx::awaitCancelled, task -> Thread.ofVirtual().start(task));
    CompletableFuture.anyOf(gate, stopped).join();
    if (!gate.isDone()) {
      reports.add("cancelled:" + stopped.join().describe());
      throw ctx.cancelledError();
    }
  }
}
