package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertNotEquals;
import static org.junit.jupiter.api.Assertions.assertNotSame;
import static org.junit.jupiter.api.Assertions.assertSame;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import io.grpc.ManagedChannel;
import io.grpc.netty.NettyChannelBuilder;
import java.util.ArrayList;
import java.util.List;
import java.util.Optional;
import org.junit.jupiter.api.AfterEach;
import org.junit.jupiter.api.Test;

/** The connections a client owns: one shared by its rpcs, and one made for a single request. */
class ConnectionPoolTest {
  /** Makes channels that connect to nothing until something is sent on them. */
  private final List<ManagedChannel> made = new ArrayList<>();

  private final ConnectionPool pool =
      new ConnectionPool(() -> {
        ManagedChannel channel =
            NettyChannelBuilder.forAddress("localhost", 1).usePlaintext().build();
        made.add(channel);
        return channel;
      });

  @AfterEach
  void closeEverything() {
    made.forEach(ManagedChannel::shutdownNow);
  }

  @Test
  void aPoolMakesNoConnectionUntilSomethingIsSentOnIt() {
    assertEquals(0, made.size());
  }

  @Test
  void theSharedConnectionIsMadeOnFirstUseAndKept() {
    ConnectionPool.Lease first = pool.shared();
    ConnectionPool.Lease second = pool.shared();
    assertEquals(1, made.size());
    assertSame(first.channel(), second.channel());
    assertEquals(first.generation(), second.generation());
  }

  @Test
  void aFreshConnectionIsANewOneEveryTimeAndNeverTheSharedOne() {
    ConnectionPool.Lease shared = pool.shared();
    ConnectionPool.Lease first = pool.fresh();
    ConnectionPool.Lease second = pool.fresh();
    assertEquals(3, made.size());
    assertNotSame(shared.channel(), first.channel());
    assertNotSame(first.channel(), second.channel());
    assertNotEquals(shared.generation(), first.generation());
    assertNotEquals(first.generation(), second.generation());
  }

  @Test
  void generationsOnlyGrow() {
    Generation first = pool.shared().generation();
    Generation fresh = pool.fresh().generation();
    pool.abandon(Optional.of(first));
    Generation replacement = pool.shared().generation();
    assertTrue(first.id() < fresh.id());
    assertTrue(fresh.id() < replacement.id());
  }

  @Test
  void releasingAFreshConnectionClosesItAndLeavesTheSharedOneOpen() {
    ConnectionPool.Lease shared = pool.shared();
    ConnectionPool.Lease fresh = pool.fresh();
    fresh.release();
    assertTrue(fresh.channel().isShutdown());
    assertFalse(shared.channel().isShutdown());
  }

  @Test
  void releasingTheSharedConnectionLeavesItOpenForTheNextRpc() {
    ConnectionPool.Lease shared = pool.shared();
    shared.release();
    assertFalse(shared.channel().isShutdown());
    assertSame(shared.channel(), pool.shared().channel());
  }

  @Test
  void aSharedConnectionThatFailedIsGivenUpAndTheNextRpcMakesANewOne() {
    ConnectionPool.Lease failed = pool.shared();
    pool.abandon(Optional.of(failed.generation()));
    ConnectionPool.Lease next = pool.shared();
    assertEquals(2, made.size());
    assertNotSame(failed.channel(), next.channel());
    assertTrue(failed.channel().isShutdown());
    assertFalse(next.channel().isShutdown());
  }

  @Test
  void aConnectionMadeSinceTheFailedOneWasSentOnIsNotTheOneThatFailedAndIsKept() {
    ConnectionPool.Lease failed = pool.shared();
    pool.abandon(Optional.of(failed.generation()));
    ConnectionPool.Lease next = pool.shared();
    pool.abandon(Optional.of(failed.generation()));
    assertSame(next.channel(), pool.shared().channel());
    assertFalse(next.channel().isShutdown());
    assertEquals(2, made.size());
  }

  @Test
  void aFailureThatNamesNoConnectionGivesUpTheOneHeld() {
    ConnectionPool.Lease held = pool.shared();
    pool.abandon(Optional.empty());
    assertTrue(held.channel().isShutdown());
    assertNotSame(held.channel(), pool.shared().channel());
  }

  @Test
  void givingUpWhenNoConnectionIsHeldMakesNoneAndFailsNothing() {
    pool.abandon(Optional.empty());
    pool.abandon(Optional.of(new Generation(7)));
    assertEquals(0, made.size());
  }

  @Test
  void aFreshConnectionThatFailedLeavesTheSharedOneAlone() {
    ConnectionPool.Lease shared = pool.shared();
    ConnectionPool.Lease fresh = pool.fresh();
    pool.abandon(Optional.of(fresh.generation()));
    assertFalse(shared.channel().isShutdown());
    assertSame(shared.channel(), pool.shared().channel());
  }

  @Test
  void closingThePoolClosesTheSharedConnectionAndEveryFreshOneStillOpen() {
    ConnectionPool.Lease shared = pool.shared();
    ConnectionPool.Lease open = pool.fresh();
    ConnectionPool.Lease released = pool.fresh();
    released.release();
    pool.close();
    assertTrue(shared.channel().isShutdown());
    assertTrue(open.channel().isShutdown());
    assertTrue(released.channel().isShutdown());
  }

  @Test
  void aClosedPoolRefusesToMakeAConnection() {
    pool.close();
    IllegalStateException refused = assertThrows(IllegalStateException.class, pool::shared);
    assertEquals("the client is closed", refused.getMessage());
    assertEquals(
        "the client is closed",
        assertThrows(IllegalStateException.class, pool::fresh).getMessage());
    assertEquals(0, made.size());
  }

  @Test
  void closingAPoolTwiceIsAsClosingItOnce() {
    pool.shared();
    pool.close();
    pool.close();
    assertEquals(1, made.size());
  }
}
