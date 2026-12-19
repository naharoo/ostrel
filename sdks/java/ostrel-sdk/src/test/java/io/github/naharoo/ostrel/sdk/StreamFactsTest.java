package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertTrue;

import io.github.naharoo.ostrel.sdk.wire.CancelRequest;
import io.github.naharoo.ostrel.sdk.wire.GatewayGrpc;
import io.grpc.CallOptions;
import io.grpc.ManagedChannel;
import io.grpc.Status;
import io.grpc.StatusRuntimeException;
import io.grpc.netty.NettyChannelBuilder;
import io.grpc.stub.ClientCalls;
import java.io.IOException;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.Socket;
import java.util.concurrent.TimeUnit;
import org.junit.jupiter.api.Test;

/**
 * What the stream of an rpc shows of whether a node could have read it, against the connection
 * faults a node and a network make.
 */
class StreamFactsTest {
  private static final long FAILURE_BOUND_SECONDS = 60;

  private static ManagedChannel channelTo(int port) {
    return NettyChannelBuilder.forAddress("127.0.0.1", port).usePlaintext().disableRetry().build();
  }

  /** What one cancel rpc ended with, and what its stream showed. */
  private record Ended(RpcStatus status, StreamFacts facts) {}

  private static Ended cancelOn(ManagedChannel channel) {
    StreamFacts facts = new StreamFacts();
    try {
      ClientCalls.blockingUnaryCall(
          channel.newCall(
              GatewayGrpc.getCancelMethod(),
              CallOptions.DEFAULT
                  .withStreamTracerFactory(facts.factory())
                  .withDeadlineAfter(FAILURE_BOUND_SECONDS, TimeUnit.SECONDS)),
          CancelRequest.getDefaultInstance());
      return new Ended(null, facts);
    } catch (StatusRuntimeException failed) {
      return new Ended(facts.statusOf(failed.getStatus()), facts);
    }
  }

  private static Ended cancelAgainst(RawPeer.Behaviour behaviour) {
    try (RawPeer peer = new RawPeer(behaviour)) {
      ManagedChannel channel = channelTo(peer.port());
      try {
        return cancelOn(channel);
      } finally {
        channel.shutdownNow();
      }
    }
  }

  @Test
  void aConnectionThatCannotBeMadeProvesTheRequestWasNeverWritten() throws IOException {
    try (Socket held = new Socket()) {
      held.bind(new InetSocketAddress(InetAddress.getByAddress(new byte[] {127, 0, 0, 1}), 0));
      ManagedChannel channel = channelTo(held.getLocalPort());
      try {
        Ended ended = cancelOn(channel);
        assertEquals(RpcCode.UNAVAILABLE, ended.status.code());
        assertFalse(ended.facts.headersWritten());
        assertTrue(ended.status.provesNeverWritten());
        assertFalse(ended.status.writtenByGateway());
      } finally {
        channel.shutdownNow();
      }
    }
  }

  @Test
  void aStreamThePeerResetsRefusedStreamProvesTheRequestWasNeverRead() {
    Ended ended = cancelAgainst(RawPeer.refuseStream());
    assertEquals(RpcCode.UNAVAILABLE, ended.status.code());
    assertTrue(ended.facts.headersWritten());
    assertTrue(ended.status.provesNeverWritten());
    assertFalse(ended.status.writtenByGateway());
  }

  @Test
  void aGoAwayProvesNothingThoughItNamesNoStreamAsProcessed() {
    Ended ended = cancelAgainst(RawPeer.goAwayProcessingNothing());
    assertEquals(RpcCode.UNAVAILABLE, ended.status.code());
    assertTrue(ended.facts.headersWritten());
    assertFalse(ended.status.provesNeverWritten());
    assertFalse(ended.status.writtenByGateway());
  }

  @Test
  void aConnectionClosedAfterTheHeadersWereReadProvesNothing() {
    Ended ended = cancelAgainst(RawPeer.closeConnection());
    assertEquals(RpcCode.UNAVAILABLE, ended.status.code());
    assertTrue(ended.facts.headersWritten());
    assertFalse(ended.status.provesNeverWritten());
    assertFalse(ended.status.writtenByGateway());
  }

  @Test
  void aRefusedStreamThePeerAnsweredFirstProvesNothingBecauseItReadTheRequest() {
    Ended ended = cancelAgainst(RawPeer.answerThenRefuseStream());
    assertEquals(RpcCode.UNAVAILABLE, ended.status.code());
    assertTrue(ended.facts.headersWritten());
    assertTrue(ended.facts.answered());
    assertFalse(ended.status.provesNeverWritten());
  }

  @Test
  void aStatusTheGatewayWroteIsItsAnswerAndProvesNothingWhateverItsWords() {
    Ended ended =
        cancelAgainst(
            RawPeer.trailersOnly(
                Status.Code.UNAVAILABLE.value(), "HTTP/2 error code: REFUSED_STREAM"));
    assertEquals(RpcCode.UNAVAILABLE, ended.status.code());
    assertEquals("HTTP/2 error code: REFUSED_STREAM", ended.status.message());
    assertTrue(ended.status.writtenByGateway());
    assertFalse(ended.status.provesNeverWritten());
  }

  @Test
  void aStatusTheGatewayWroteKeepsItsCodeAndMessage() {
    Ended ended =
        cancelAgainst(RawPeer.trailersOnly(Status.Code.UNAUTHENTICATED.value(), "no token"));
    assertEquals(RpcCode.UNAUTHENTICATED, ended.status.code());
    assertEquals("no token", ended.status.message());
    assertTrue(ended.status.writtenByGateway());
    assertFalse(ended.status.provesNeverWritten());
  }

  @Test
  void anRpcThePeerAnsweredIsNoFailureAndShowsTheHeadersWereWritten() {
    Ended ended = cancelAgainst(RawPeer.answerEmpty());
    assertEquals(null, ended.status);
    assertTrue(ended.facts.headersWritten());
    assertTrue(ended.facts.answered());
  }

  @Test
  void theSignalOfWrittenHeadersCompletesWhenAConnectionTookTheStreamAndNeverWhenNoneDid()
      throws IOException {
    try (RawPeer peer = new RawPeer(RawPeer.answerEmpty())) {
      ManagedChannel channel = channelTo(peer.port());
      try {
        Ended ended = cancelOn(channel);
        assertTrue(ended.facts.headersWrittenSignal().isDone());
      } finally {
        channel.shutdownNow();
      }
    }
    try (Socket held = new Socket()) {
      held.bind(new InetSocketAddress(InetAddress.getByAddress(new byte[] {127, 0, 0, 1}), 0));
      ManagedChannel channel = channelTo(held.getLocalPort());
      try {
        Ended ended = cancelOn(channel);
        assertFalse(ended.facts.headersWrittenSignal().isDone());
      } finally {
        channel.shutdownNow();
      }
    }
  }
}
