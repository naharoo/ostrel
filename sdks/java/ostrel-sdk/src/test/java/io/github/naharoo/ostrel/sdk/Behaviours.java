package io.github.naharoo.ostrel.sdk;

import java.nio.charset.StandardCharsets;
import java.util.List;
import java.util.concurrent.BlockingQueue;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.ConcurrentMap;
import java.util.concurrent.CopyOnWriteArrayList;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.function.BooleanSupplier;
import java.util.function.Supplier;

/**
 * Handlers whose behaviour a test scripts by the request text: {@code gate:n} waits for the gate
 * {@code n}, {@code cancel} waits to be stopped, {@code stubborn:n} waits to be stopped and then
 * for the gate {@code n} before it gives up, {@code fail} and {@code panic} end badly, {@code
 * progress:p:message} reports progress, anything else is echoed. Each says what it saw on a queue
 * the test reads.
 *
 * <p>A wait for a report fails as soon as it cannot be answered: the engine is idle, every handler
 * that was started has entered, and each is either ended or blocked on something that has not
 * happened. The failure bound is only the backstop for a thread that hangs.
 */
final class Behaviours {
  private static final long POLL_MILLIS = 5;

  private final BlockingQueue<String> reports = new LinkedBlockingQueue<>();
  private final ConcurrentMap<String, CompletableFuture<Void>> gates = new ConcurrentHashMap<>();
  private final AtomicInteger entered = new AtomicInteger();
  private final List<BooleanSupplier> waits = new CopyOnWriteArrayList<>();
  private volatile BooleanSupplier hopeless = () -> false;
  private volatile java.util.function.IntSupplier startedCount = () -> 0;

  /** Watches the fixture the handlers run in, so that a wait for a report can fail at once. */
  EngineFixture observed(EngineFixture fixture) {
    fixture.watchHandlers(() ->
        fixture.attempts.handlersStarted() == entered.get()
            && entered.get() == blocked() + fixture.attempts.handlersEnded());
    hopeless = fixture::nothingMoreWillHappen;
    startedCount = fixture.attempts::handlersStarted;
    return fixture;
  }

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

  /** A handler that is not scripted by its text says it entered through this. */
  void enter() {
    entered.incrementAndGet();
  }

  /** What a handler written in a test says, in the order of the others. */
  void say(String what) {
    reports.add(what);
  }

  /** Opens the gate of that name, which stays open. */
  void release(String name) {
    gate(name).complete(null);
  }

  private int blocked() {
    int count = 0;
    for (BooleanSupplier ready : waits) {
      if (!ready.getAsBoolean()) {
        count++;
      }
    }
    return count;
  }

  /**
   * Runs a wait the handler is blocked in until {@code ready} turns true, which is what lets a test
   * tell a handler that cannot go on from one that was just woken and is about to.
   */
  <T> T blockedUntil(BooleanSupplier ready, Supplier<T> wait) {
    waits.add(ready);
    try {
      return wait.get();
    } finally {
      waits.remove(ready);
    }
  }

  /**
   * The next thing a handler said, which fails at once when nothing can be said and otherwise
   * within the failure bound.
   */
  String report() {
    long deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(Background.FAILURE_BOUND_SECONDS);
    try {
      while (true) {
        String next = reports.poll(POLL_MILLIS, TimeUnit.MILLISECONDS);
        if (next != null) {
          return next;
        }
        if (hopeless.getAsBoolean()) {
          next = reports.poll();
          if (next != null) {
            return next;
          }
          throw new AssertionError(
              "no handler said anything, and none can: the engine is idle and every one of the "
                  + startedCount.getAsInt()
                  + " handlers started is ended or blocked");
        }
        if (System.nanoTime() > deadline) {
          throw new AssertionError(
              "no handler said anything in " + Background.FAILURE_BOUND_SECONDS + "s");
        }
      }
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
    enter();
    String text = new String(request, StandardCharsets.UTF_8);
    reports.add("started:" + text);
    String[] parts = text.split(":", 3);
    return switch (parts[0]) {
      case "gate" -> {
        waitAt(ctx, parts[1]);
        yield ("released:" + parts[1]).getBytes(StandardCharsets.UTF_8);
      }
      case "cancel" -> {
        Cancelled why = blockedUntil(() -> ctx.cancellation().isPresent(), ctx::awaitCancelled);
        reports.add("cancelled:" + why.describe());
        throw ctx.cancelledError();
      }
      case "stubborn" -> {
        Cancelled why = blockedUntil(() -> ctx.cancellation().isPresent(), ctx::awaitCancelled);
        reports.add("cancelled:" + why.describe());
        CompletableFuture<Void> gate = gate(parts[1]);
        blockedUntil(gate::isDone, gate::join);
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
    blockedUntil(
        () -> gate.isDone() || ctx.cancellation().isPresent(),
        () -> CompletableFuture.anyOf(gate, stopped).join());
    if (!gate.isDone()) {
      reports.add("cancelled:" + stopped.join().describe());
      throw ctx.cancelledError();
    }
  }
}
