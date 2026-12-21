package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import io.github.naharoo.ostrel.sdk.wire.Identity;
import io.github.naharoo.ostrel.sdk.wire.TraceContext;
import java.time.Duration;
import java.time.Instant;
import java.util.List;
import java.util.Optional;
import java.util.OptionalInt;
import java.util.concurrent.CancellationException;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicReference;
import org.junit.jupiter.api.Test;

class CtxTest {
  private final StopSignal stop = new StopSignal();
  private final AtomicInteger wakes = new AtomicInteger();
  private final ProgressSlot slot = new ProgressSlot(wakes::incrementAndGet);

  private Ctx ctx() {
    return Ctxs.of(Invoking.unary(Invoking.CALL, 3, "x"), stop, slot);
  }

  @Test
  void aCtxSaysWhatTheNodeToldAboutTheCall() {
    Instant sooner = Invoking.DEADLINE.minusSeconds(5);
    Ctx ctx =
        Ctxs.of(
            Invoking.unary(Invoking.CALL, 3, "x")
                .setRef(new AttemptKey(Invoking.CALL, "g1", 3).toWire())
                .setIdempotencyKey("k-9")
                .setAttemptDeadline(Frames.timestamp(sooner))
                .addDeclaredErrors("OutOfStock")
                .setRequestType("a.Req")
                .setResponseType("a.Res")
                .setTenant("acme")
                .putMetadata("m", "v")
                .setForwardedToken("fwd")
                .setUser(Identity.newBuilder().setId("ana"))
                .setTrace(
                    TraceContext.newBuilder()
                        .setTraceparent("00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01")
                        .setBaggage("tier=gold")),
            stop,
            slot);
    assertEquals(Invoking.CALL, ctx.callId());
    assertEquals("g1", ctx.branch());
    assertEquals(3, ctx.attempt());
    assertEquals("acme.orders.v1.Orders/Create", ctx.op());
    assertEquals(Optional.of("k-9"), ctx.idempotencyKey());
    assertEquals(sooner, ctx.deadline());
    assertEquals(Optional.of(sooner), ctx.attemptDeadline());
    assertEquals(List.of("OutOfStock"), ctx.declaredErrors());
    assertEquals("a.Req", ctx.requestType());
    assertEquals("a.Res", ctx.responseType());
    assertEquals("billing", ctx.client().id());
    assertEquals("ana", ctx.user().orElseThrow().id());
    assertEquals("acme", ctx.tenant());
    assertEquals("v", ctx.metadata().get("m"));
    assertEquals("fwd", ctx.forwardedToken().orElseThrow().expose());
    assertEquals(Optional.of("4bf92f3577b34da6a3ce929d0e0e4736"), ctx.trace().traceId());
    assertEquals("gold", ctx.trace().baggage().get("tier"));
  }

  @Test
  void aCtxOfACallWithNoBranchKeyUserOrTokenSaysSo() {
    Ctx ctx = Ctxs.unary();
    assertEquals("", ctx.branch());
    assertEquals(Optional.empty(), ctx.idempotencyKey());
    assertEquals(Optional.empty(), ctx.user());
    assertEquals(Optional.empty(), ctx.forwardedToken());
    assertEquals(Optional.empty(), ctx.attemptDeadline());
    assertEquals("", ctx.tenant());
  }

  @Test
  void anAttemptIsNotCancelledUntilSomethingStopsItAndTheFirstReasonIsTheOneItKeeps() {
    Ctx ctx = ctx();
    assertFalse(ctx.isCancelled());
    assertEquals(Optional.empty(), ctx.cancellation());
    assertTrue(stop.stopWith(new Cancelled.DeadlinePassed()));
    assertFalse(stop.stopWith(new Cancelled.Requested("late")));
    assertTrue(ctx.isCancelled());
    assertEquals(Optional.of(new Cancelled.DeadlinePassed()), ctx.cancellation());
    assertEquals(new Cancelled.DeadlinePassed(), ctx.awaitCancelled());
    assertEquals(
        Optional.of(new Cancelled.DeadlinePassed()), ctx.awaitCancelled(Duration.ofSeconds(60)));
  }

  @Test
  void aHandlerThatWaitsToBeStoppedIsReleasedWhenSomethingStopsIt() {
    Ctx ctx = ctx();
    CompletableFuture<Cancelled> waiting = Background.run(ctx::awaitCancelled);
    Background.awaitParked(waiting);
    assertFalse(waiting.isDone());
    stop.stopWith(new Cancelled.Requested("because"));
    assertEquals(new Cancelled.Requested("because"), Background.await(waiting));
    CompletableFuture<Optional<Cancelled>> bounded =
        Background.run(() -> ctx.awaitCancelled(Duration.ofSeconds(60)));
    assertEquals(Optional.of(new Cancelled.Requested("because")), Background.await(bounded));
  }

  @Test
  void aBoundedWaitThatNothingStopsEndsEmptyAtItsBoundAndAZeroBoundDoesNotWait() {
    Ctx ctx = ctx();
    assertEquals(Optional.empty(), ctx.awaitCancelled(Duration.ZERO));
    assertEquals(Optional.empty(), ctx.awaitCancelled(Duration.ofMillis(1)));
    assertEquals(Optional.empty(), ctx.awaitCancelled(Duration.ofMillis(-5)));
  }

  @Test
  void aHandlerInterruptedWhileItWaitsToBeStoppedKeepsItsInterruptAndStopsWaiting() {
    Ctx ctx = ctx();
    for (boolean bounded : new boolean[] {false, true}) {
      AtomicReference<Thread> waiter = new AtomicReference<>();
      CompletableFuture<Boolean> waiting =
          Background.run(() -> {
            waiter.set(Thread.currentThread());
            try {
              if (bounded) {
                ctx.awaitCancelled(Duration.ofSeconds(60));
              } else {
                ctx.awaitCancelled();
              }
              return false;
            } catch (CancellationException interrupted) {
              return Thread.currentThread().isInterrupted()
                  && interrupted
                      .getMessage()
                      .equals(
                          "the thread of the handler was interrupted while it waited to be"
                              + " stopped");
            }
          });
      Background.awaitParked(waiting);
      waiter.get().interrupt();
      assertTrue(Background.await(waiting));
    }
  }

  @Test
  void theErrorAHandlerReturnsToSayItWasCancelledIsTheCancelledKind() {
    assertEquals(HandlerException.Kind.CANCELLED, ctx().cancelledError().kind());
  }

  @Test
  void aProgressReportReplacesTheOneBeforeAndWakesTheResponderEachTime() {
    Ctx ctx = ctx();
    ctx.progress(10, "one");
    ctx.progress(20, "two");
    assertEquals(2, wakes.get());
    assertTrue(slot.isWaiting());
    assertEquals(Optional.of(new Progress(OptionalInt.of(20), "two")), slot.take());
    assertFalse(slot.isWaiting());
    assertEquals(Optional.empty(), slot.take());
  }

  @Test
  void aProgressOfAMessageAloneHasNoPercentAndAPercentOfZeroOrOneHundredIsKept() {
    Ctx ctx = ctx();
    ctx.progress("working");
    assertEquals(Optional.of(new Progress(OptionalInt.empty(), "working")), slot.take());
    ctx.progress(0, "");
    assertEquals(Optional.of(new Progress(OptionalInt.of(0), "")), slot.take());
    ctx.progress(100, "done");
    assertEquals(Optional.of(new Progress(OptionalInt.of(100), "done")), slot.take());
  }

  @Test
  void aReportTheNodeWouldRefuseIsDroppedAndTheFirstOfAnInvocationIsTheOneLogged() {
    Ctx ctx = ctx();
    ctx.progress(101, "over");
    assertEquals(Optional.empty(), slot.take());
    assertEquals(0, wakes.get());
    ctx.progress(50, "x".repeat(257));
    assertEquals(Optional.empty(), slot.take());
    assertFalse(slot.firstRefusal(), "the first refusal was logged, so this is not the first");
    ctx.progress(50, "x".repeat(256));
    assertEquals(256, slot.take().orElseThrow().message().length());
    ctx.progress(50, "😀".repeat(256));
    assertTrue(slot.take().isPresent(), "256 characters, each of two chars, are within the bound");
    ctx.progress("😀".repeat(257));
    assertEquals(Optional.empty(), slot.take());
  }

  @Test
  void aNegativePercentIsAnIllegalArgument() {
    IllegalArgumentException refused =
        assertThrows(IllegalArgumentException.class, () -> ctx().progress(-1, "x"));
    assertEquals("a progress of -1 percent is negative", refused.getMessage());
    assertEquals(Optional.empty(), slot.take());
  }
}
