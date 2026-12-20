package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertTrue;

import io.github.naharoo.ostrel.sdk.wire.Accepted;
import io.github.naharoo.ostrel.sdk.wire.AttachClientFrame;
import io.github.naharoo.ostrel.sdk.wire.AttachHeader;
import io.github.naharoo.ostrel.sdk.wire.CallHeader;
import io.github.naharoo.ostrel.sdk.wire.CallState;
import io.github.naharoo.ostrel.sdk.wire.CallStatus;
import io.github.naharoo.ostrel.sdk.wire.CancelRequest;
import io.github.naharoo.ostrel.sdk.wire.CancelResponse;
import io.github.naharoo.ostrel.sdk.wire.Final;
import io.github.naharoo.ostrel.sdk.wire.GatewayGrpc;
import io.github.naharoo.ostrel.sdk.wire.GetCallRequest;
import io.github.naharoo.ostrel.sdk.wire.InvokeClientFrame;
import io.github.naharoo.ostrel.sdk.wire.InvokeServerFrame;
import io.github.naharoo.ostrel.sdk.wire.Outcome;
import io.github.naharoo.ostrel.sdk.wire.OutcomeCode;
import io.github.naharoo.ostrel.sdk.wire.SessionClientFrame;
import io.github.naharoo.ostrel.sdk.wire.SessionServerFrame;
import io.github.naharoo.ostrel.sdk.wire.Welcome;
import io.grpc.Status;
import io.grpc.stub.StreamObserver;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.Socket;
import java.util.Optional;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.TimeoutException;
import org.junit.jupiter.api.Test;

/** The rpcs of the Gateway service as the client sends them over a real connection. */
class GrpcRpcsTest {
  private static final long FAILURE_BOUND_SECONDS = 60;
  private static final AccessToken TOKEN = new AccessToken("tok-1");

  /** A node that records what it reads and answers each rpc from a script. */
  private static final class Scripted extends GatewayGrpc.GatewayImplBase {
    final CompletableFuture<InvokeClientFrame> invoked = new CompletableFuture<>();
    final CompletableFuture<AttachClientFrame> attached = new CompletableFuture<>();
    final CompletableFuture<SessionClientFrame> sessionOpened = new CompletableFuture<>();
    final CompletableFuture<Void> sessionHalfClosed = new CompletableFuture<>();
    final CompletableFuture<InvokeClientFrame> invokeFrameAfterHeader = new CompletableFuture<>();
    final CompletableFuture<Boolean> invokeHalfClosed = new CompletableFuture<>();
    volatile boolean answerInvoke = true;
    volatile Status refuseInvoke;

    @Override
    public StreamObserver<InvokeClientFrame> invoke(StreamObserver<InvokeServerFrame> answers) {
      if (refuseInvoke != null) {
        answers.onError(refuseInvoke.asRuntimeException());
        return new StreamObserver<>() {
          @Override
          public void onNext(InvokeClientFrame frame) {}

          @Override
          public void onError(Throwable failure) {}

          @Override
          public void onCompleted() {}
        };
      }
      return new StreamObserver<>() {
        @Override
        public void onNext(InvokeClientFrame frame) {
          if (!invoked.isDone()) {
            invoked.complete(frame);
            if (answerInvoke) {
              answers.onNext(
                  InvokeServerFrame.newBuilder()
                      .setAccepted(Accepted.newBuilder().setCallId("c_1"))
                      .build());
              answers.onNext(
                  InvokeServerFrame.newBuilder()
                      .setFinal(
                          Final.newBuilder()
                              .setOutcome(Outcome.newBuilder().setCode(OutcomeCode.OK)))
                      .build());
              answers.onCompleted();
            }
          } else {
            invokeFrameAfterHeader.complete(frame);
          }
        }

        @Override
        public void onError(Throwable failure) {
          invokeHalfClosed.complete(false);
        }

        @Override
        public void onCompleted() {
          invokeHalfClosed.complete(true);
          if (!answerInvoke) {
            answers.onCompleted();
          }
        }
      };
    }

    @Override
    public StreamObserver<AttachClientFrame> attach(StreamObserver<InvokeServerFrame> answers) {
      return new StreamObserver<>() {
        @Override
        public void onNext(AttachClientFrame frame) {
          attached.complete(frame);
          answers.onNext(
              InvokeServerFrame.newBuilder()
                  .setAccepted(Accepted.newBuilder().setCallId("c_1"))
                  .build());
        }

        @Override
        public void onError(Throwable failure) {}

        @Override
        public void onCompleted() {
          answers.onCompleted();
        }
      };
    }

    @Override
    public void cancel(CancelRequest request, StreamObserver<CancelResponse> answers) {
      answers.onNext(
          CancelResponse.newBuilder()
              .setStatus(
                  CallStatus.newBuilder()
                      .setCallId(request.getCallId())
                      .setState(CallState.RUNNING)
                      .setCancelRequested(true))
              .build());
      answers.onCompleted();
    }

    @Override
    public void getCall(GetCallRequest request, StreamObserver<CallStatus> answers) {
      answers.onNext(
          CallStatus.newBuilder()
              .setCallId(request.getCallId())
              .setState(CallState.QUEUED)
              .build());
      answers.onCompleted();
    }

    @Override
    public StreamObserver<SessionClientFrame> session(StreamObserver<SessionServerFrame> answers) {
      return new StreamObserver<>() {
        @Override
        public void onNext(SessionClientFrame frame) {
          sessionOpened.complete(frame);
          answers.onNext(
              SessionServerFrame.newBuilder()
                  .setWelcome(Welcome.newBuilder().setSessionId("s_1"))
                  .build());
        }

        @Override
        public void onError(Throwable failure) {}

        @Override
        public void onCompleted() {
          sessionHalfClosed.complete(null);
          answers.onCompleted();
        }
      };
    }
  }

  private static <T> T within(CompletableFuture<T> future) throws Exception {
    try {
      return future.get(FAILURE_BOUND_SECONDS, TimeUnit.SECONDS);
    } catch (TimeoutException late) {
      throw new AssertionError("nothing happened in " + FAILURE_BOUND_SECONDS + "s", late);
    }
  }

  private static GrpcRpcs rpcsTo(FakeNode node) {
    return GrpcRpcs.over(
        new ConnectionPool(
            () -> GrpcRpcs.dial(node.endpoint(), Optional.empty(), Bounds.defaults())));
  }

  private static CallHeader header() {
    return CallHeader.newBuilder().setOp("acme.orders.v1.Orders/Create").build();
  }

  @Test
  void anInvokeNamesTheClientTheSdkAndTheFeaturesItUsesAndWritesTheHeaderFirst() throws Exception {
    Scripted script = new Scripted();
    try (FakeNode node = new FakeNode(script)) {
      GrpcRpcs rpcs = rpcsTo(node);
      Asking<Conversation> asking = rpcs.invoke(header(), TOKEN, Following.RESULT, Link.SHARED);
      Conversation conversation = within(asking.answer());
      assertEquals(header(), within(script.invoked).getHeader());
      FakeNode.Arrived arrived = node.arrived("Invoke").get(0);
      assertEquals("Bearer tok-1", arrived.header("authorization"));
      assertEquals("ostrel-java/" + Runtime.version(), arrived.header("ostrel-sdk"));
      assertEquals("attach,cancel_by_key,moved,progress", arrived.header("ostrel-capabilities"));
      conversation.close();
      rpcs.close();
    }
  }

  @Test
  void anInvokeThatFollowsBranchesAlsoListsBroadcast() throws Exception {
    Scripted script = new Scripted();
    try (FakeNode node = new FakeNode(script)) {
      GrpcRpcs rpcs = rpcsTo(node);
      within(rpcs.invoke(header(), TOKEN, Following.BRANCHES, Link.SHARED).answer()).close();
      assertEquals(
          "attach,broadcast,cancel_by_key,moved,progress",
          node.arrived("Invoke").get(0).header("ostrel-capabilities"));
      rpcs.close();
    }
  }

  @Test
  void anAttachNamesTheClientTheSdkAndTheFeaturesItUsesAndWritesTheHeaderFirst() throws Exception {
    Scripted script = new Scripted();
    try (FakeNode node = new FakeNode(script)) {
      GrpcRpcs rpcs = rpcsTo(node);
      AttachHeader attach = AttachHeader.newBuilder().setCallId("c_1").setExpectedOp("op").build();
      Conversation opened = within(rpcs.attach(attach, TOKEN, Following.RESULT).answer());
      assertEquals(attach, within(script.attached).getHeader());
      opened.close();
      FakeNode.Arrived arrived = node.arrived("Attach").get(0);
      assertEquals("Bearer tok-1", arrived.header("authorization"));
      assertEquals("ostrel-java/" + Runtime.version(), arrived.header("ostrel-sdk"));
      assertEquals("attach,cancel_by_key,moved,progress", arrived.header("ostrel-capabilities"));
      rpcs.close();
    }
  }

  @Test
  void aCancelAndAStatusReadNameTheClientTheSdkAndTheFeaturesItUses() throws Exception {
    Scripted script = new Scripted();
    try (FakeNode node = new FakeNode(script)) {
      GrpcRpcs rpcs = rpcsTo(node);
      CallStatus cancelled =
          within(
              rpcs.cancel(CancelRequest.newBuilder().setCallId("c_9").setReason("r").build(), TOKEN)
                  .answer());
      assertEquals("c_9", cancelled.getCallId());
      assertTrue(cancelled.getCancelRequested());
      CallStatus read =
          within(
              rpcs.callStatus(GetCallRequest.newBuilder().setCallId("c_8").build(), TOKEN)
                  .answer());
      assertEquals("c_8", read.getCallId());
      assertEquals(CallState.QUEUED, read.getState());
      for (String method : new String[] {"Cancel", "GetCall"}) {
        FakeNode.Arrived arrived = node.arrived(method).get(0);
        assertEquals("Bearer tok-1", arrived.header("authorization"), method);
        assertEquals("ostrel-java/" + Runtime.version(), arrived.header("ostrel-sdk"), method);
        assertEquals(
            "attach,cancel_by_key,moved,progress", arrived.header("ostrel-capabilities"), method);
      }
      rpcs.close();
    }
  }

  @Test
  void aCancelThatAnswersNoCallStatusIsAnInternalFailureOfTheGateway() throws Exception {
    GatewayGrpc.GatewayImplBase empty =
        new GatewayGrpc.GatewayImplBase() {
          @Override
          public void cancel(CancelRequest request, StreamObserver<CancelResponse> answers) {
            answers.onNext(CancelResponse.getDefaultInstance());
            answers.onCompleted();
          }
        };
    try (FakeNode node = new FakeNode(empty)) {
      GrpcRpcs rpcs = rpcsTo(node);
      ExecutionException failed =
          org.junit.jupiter.api.Assertions.assertThrows(
              ExecutionException.class,
              () -> within(rpcs.cancel(CancelRequest.getDefaultInstance(), TOKEN).answer()));
      RpcStatusException status = assertInstanceOf(RpcStatusException.class, failed.getCause());
      assertEquals(RpcCode.INTERNAL, status.status().code());
      assertEquals("a cancel answered no call status", status.status().message());
      rpcs.close();
    }
  }

  @Test
  void aSessionNamesTheSameSdkAndTheSameFeaturesInItsHeadersAsInItsHello() throws Exception {
    Scripted script = new Scripted();
    try (FakeNode node = new FakeNode(script)) {
      GrpcRpcs rpcs = rpcsTo(node);
      SessionStream session =
          within(rpcs.session(SessionHandshake.hello(Optional.empty()), TOKEN).answer());
      SessionClientFrame hello = within(script.sessionOpened);
      FakeNode.Arrived arrived = node.arrived("Session").get(0);
      assertEquals(Capabilities.responderHeader(), arrived.header("ostrel-capabilities"));
      assertEquals(
          arrived.header("ostrel-capabilities"),
          String.join(",", hello.getHello().getCapabilitiesList()));
      assertEquals(
          arrived.header("ostrel-sdk"),
          hello.getHello().getSdk() + "/" + hello.getHello().getSdkVersion());
      assertEquals("Bearer tok-1", arrived.header("authorization"));
      StreamEvent<SessionServerFrame> first = within(session.next());
      assertEquals(
          "s_1",
          assertInstanceOf(StreamEvent.Frame.class, first).frame() instanceof SessionServerFrame f
              ? f.getWelcome().getSessionId()
              : "");
      session.cancel();
      rpcs.close();
    }
  }

  @Test
  void aSessionTheResponderHalfClosesIsHalfClosedForTheNodeAndTheNodeThenEndsItsSide()
      throws Exception {
    Scripted script = new Scripted();
    try (FakeNode node = new FakeNode(script)) {
      GrpcRpcs rpcs = rpcsTo(node);
      SessionStream session =
          within(rpcs.session(SessionHandshake.hello(Optional.empty()), TOKEN).answer());
      within(script.sessionOpened);
      within(session.next());
      session.halfClose();
      within(script.sessionHalfClosed);
      StreamEvent<SessionServerFrame> ended = within(session.next());
      assertInstanceOf(StreamEvent.End.class, ended);
      rpcs.close();
    }
  }

  @Test
  void theFramesOfAStreamAreReadInOrderAndItsStatusEndsThemForGood() throws Exception {
    Scripted script = new Scripted();
    try (FakeNode node = new FakeNode(script)) {
      GrpcRpcs rpcs = rpcsTo(node);
      Conversation conversation =
          within(rpcs.invoke(header(), TOKEN, Following.RESULT, Link.SHARED).answer());
      StreamEvent<InvokeServerFrame> accepted = within(conversation.next());
      StreamEvent<InvokeServerFrame> finalFrame = within(conversation.next());
      StreamEvent<InvokeServerFrame> end = within(conversation.next());
      assertEquals(
          InvokeServerFrame.FrameCase.ACCEPTED,
          ((StreamEvent.Frame<InvokeServerFrame>) accepted).frame().getFrameCase());
      assertEquals(
          InvokeServerFrame.FrameCase.FINAL,
          ((StreamEvent.Frame<InvokeServerFrame>) finalFrame).frame().getFrameCase());
      RpcStatus status = ((StreamEvent.End<InvokeServerFrame>) end).status();
      assertEquals(RpcCode.OK, status.code());
      assertTrue(status.writtenByGateway());
      assertEquals(end, within(conversation.next()));
      rpcs.close();
    }
  }

  @Test
  void aDetachWritesTheDetachFrameAndLeavesTheStreamOpenForTheNodeToCloseOrTheClientToReset()
      throws Exception {
    Scripted script = new Scripted();
    script.answerInvoke = false;
    try (FakeNode node = new FakeNode(script)) {
      GrpcRpcs rpcs = rpcsTo(node);
      Conversation conversation =
          within(rpcs.invoke(header(), TOKEN, Following.RESULT, Link.SHARED).answer());
      within(script.invoked);
      conversation.detach();
      assertEquals(
          InvokeClientFrame.FrameCase.DETACH, within(script.invokeFrameAfterHeader).getFrameCase());
      conversation.close();
      assertFalse(within(script.invokeHalfClosed));
      rpcs.close();
    }
  }

  @Test
  void aStatusTheNodeRefusesAnInvokeWithIsItsAnswerAndFailsTheOpening() throws Exception {
    Scripted script = new Scripted();
    script.refuseInvoke = Status.UNAUTHENTICATED.withDescription("no token");
    try (FakeNode node = new FakeNode(script)) {
      node.earlyHeaders = false;
      GrpcRpcs rpcs = rpcsTo(node);
      ExecutionException failed =
          org.junit.jupiter.api.Assertions.assertThrows(
              ExecutionException.class,
              () -> within(rpcs.invoke(header(), TOKEN, Following.RESULT, Link.SHARED).answer()));
      RpcStatus status = assertInstanceOf(RpcStatusException.class, failed.getCause()).status();
      assertEquals(RpcCode.UNAUTHENTICATED, status.code());
      assertEquals("no token", status.message());
      assertTrue(status.writtenByGateway());
      assertFalse(status.provesNeverWritten());
      rpcs.close();
    }
  }

  @Test
  void aNodeThatCannotBeReachedFailsTheOpeningWithTheProofThatNothingWasWritten() throws Exception {
    try (Socket held = new Socket()) {
      held.bind(new InetSocketAddress(InetAddress.getByAddress(new byte[] {127, 0, 0, 1}), 0));
      Endpoint endpoint = Endpoint.parse("http://127.0.0.1:" + held.getLocalPort());
      GrpcRpcs rpcs =
          GrpcRpcs.over(
              new ConnectionPool(
                  () -> GrpcRpcs.dial(endpoint, Optional.empty(), Bounds.defaults())));
      Asking<Conversation> asking = rpcs.invoke(header(), TOKEN, Following.RESULT, Link.SHARED);
      ExecutionException failed =
          org.junit.jupiter.api.Assertions.assertThrows(
              ExecutionException.class, () -> within(asking.answer()));
      RpcStatus status = assertInstanceOf(RpcStatusException.class, failed.getCause()).status();
      assertEquals(RpcCode.UNAVAILABLE, status.code());
      assertTrue(status.provesNeverWritten());
      assertFalse(asking.connected().isDone());
      rpcs.close();
    }
  }

  @Test
  void anRpcIsConnectedOnceTheConnectionTookItsHeadersAndBeforeTheNodeAnswers() throws Exception {
    Scripted script = new Scripted();
    script.answerInvoke = false;
    try (FakeNode node = new FakeNode(script)) {
      GrpcRpcs rpcs = rpcsTo(node);
      Asking<Conversation> asking = rpcs.invoke(header(), TOKEN, Following.RESULT, Link.SHARED);
      within(asking.connected());
      within(asking.answer()).close();
      rpcs.close();
    }
  }

  @Test
  void theSharedConnectionCarriesEveryRpcAndAFreshOneCarriesItsRequestAlone() throws Exception {
    Scripted script = new Scripted();
    script.answerInvoke = false;
    try (FakeNode node = new FakeNode(script)) {
      GrpcRpcs rpcs = rpcsTo(node);
      within(rpcs.cancel(CancelRequest.getDefaultInstance(), TOKEN).answer());
      within(rpcs.callStatus(GetCallRequest.getDefaultInstance(), TOKEN).answer());
      assertEquals(1, node.connections());
      Asking<Conversation> fresh = rpcs.invoke(header(), TOKEN, Following.RESULT, Link.FRESH);
      within(fresh.answer());
      assertEquals(2, node.connections());
      within(rpcs.callStatus(GetCallRequest.getDefaultInstance(), TOKEN).answer());
      assertEquals(2, node.connections());
      rpcs.close();
    }
  }

  @Test
  void aConnectionGivenUpIsReplacedByTheNextRpcOnly() throws Exception {
    Scripted script = new Scripted();
    try (FakeNode node = new FakeNode(script)) {
      GrpcRpcs rpcs = rpcsTo(node);
      Asking<CallStatus> first = rpcs.callStatus(GetCallRequest.getDefaultInstance(), TOKEN);
      within(first.answer());
      assertEquals(1, node.connections());
      rpcs.abandon(Optional.of(first.generation()));
      assertEquals(1, node.connections());
      within(rpcs.callStatus(GetCallRequest.getDefaultInstance(), TOKEN).answer());
      assertEquals(2, node.connections());
      rpcs.close();
    }
  }

  @Test
  void aMessageLargerThanTheBoundOfDecodingFailsItsStreamAsExhausted() throws Exception {
    GatewayGrpc.GatewayImplBase large =
        new GatewayGrpc.GatewayImplBase() {
          @Override
          public void getCall(GetCallRequest request, StreamObserver<CallStatus> answers) {
            answers.onNext(CallStatus.newBuilder().setCallId("c".repeat(4096)).build());
            answers.onCompleted();
          }
        };
    try (FakeNode node = new FakeNode(large)) {
      Bounds small = Bounds.defaults().withMaxDecodingMessageBytes(1024);
      GrpcRpcs rpcs =
          GrpcRpcs.over(
              new ConnectionPool(() -> GrpcRpcs.dial(node.endpoint(), Optional.empty(), small)));
      ExecutionException failed =
          org.junit.jupiter.api.Assertions.assertThrows(
              ExecutionException.class,
              () -> within(rpcs.callStatus(GetCallRequest.getDefaultInstance(), TOKEN).answer()));
      assertEquals(
          RpcCode.RESOURCE_EXHAUSTED,
          assertInstanceOf(RpcStatusException.class, failed.getCause()).status().code());
      rpcs.close();
    }
  }

  @Test
  void anAccessTokenNoHeaderCanCarryRefusesTheRpcBeforeAnythingIsWritten() throws Exception {
    Scripted script = new Scripted();
    try (FakeNode node = new FakeNode(script)) {
      GrpcRpcs rpcs = rpcsTo(node);
      for (String bad : new String[] {"tok\nen", "tok\u00e9n"}) {
        ExecutionException failed =
            org.junit.jupiter.api.Assertions.assertThrows(
                ExecutionException.class,
                () ->
                    within(
                        rpcs.invoke(header(), new AccessToken(bad), Following.RESULT, Link.SHARED)
                            .answer()));
        RpcStatus status = assertInstanceOf(RpcStatusException.class, failed.getCause()).status();
        assertEquals(RpcCode.INVALID_ARGUMENT, status.code());
        assertEquals("the access token is no metadata value", status.message());
        assertTrue(status.provesNeverWritten());
      }
      assertEquals(0, node.arrived("Invoke").size());
      assertEquals(0, node.connections());
      rpcs.close();
    }
  }

  @Test
  void aCertificateAuthorityThatHoldsNoCertificateCannotMakeAConnection() throws Exception {
    java.nio.file.Path empty = java.nio.file.Files.createTempFile("ostrel-authority", ".pem");
    try {
      IllegalStateException refused =
          org.junit.jupiter.api.Assertions.assertThrows(
              IllegalStateException.class,
              () ->
                  GrpcRpcs.dial(
                      Endpoint.parse("https://127.0.0.1:1"),
                      Optional.of(empty),
                      Bounds.defaults()));
      assertTrue(
          refused
              .getMessage()
              .startsWith("the certificate authority in `" + empty + "` cannot verify a gateway"),
          refused.getMessage());
    } finally {
      java.nio.file.Files.delete(empty);
    }
  }

  @Test
  void aStreamingInvokeListsOnlyStreamsAndWritesTheHeaderFirstAndThenWhateverTheCallerWrites()
      throws Exception {
    Scripted script = new Scripted();
    script.answerInvoke = false;
    try (FakeNode node = new FakeNode(script)) {
      GrpcRpcs rpcs = rpcsTo(node);
      Conversation conversation = within(rpcs.invokeStreaming(header(), TOKEN).answer());
      assertEquals(header(), within(script.invoked).getHeader());
      FakeNode.Arrived arrived = node.arrived("Invoke").get(0);
      assertEquals("Bearer tok-1", arrived.header("authorization"));
      assertEquals("ostrel-java/" + Runtime.version(), arrived.header("ostrel-sdk"));
      assertEquals("streams", arrived.header("ostrel-capabilities"));

      InvokeClientFrame item =
          InvokeClientFrame.newBuilder()
              .setItem(
                  io.github.naharoo.ostrel.sdk.wire.Item.newBuilder()
                      .setSeq(1)
                      .setPayload(com.google.protobuf.ByteString.copyFromUtf8("x")))
              .build();
      conversation.write(item);

      assertEquals(item, within(script.invokeFrameAfterHeader));
      conversation.close();
      rpcs.close();
    }
  }

  @Test
  void aFrameWrittenToAStreamTheCallerAlreadyClosedIsDroppedAndNeverFails() throws Exception {
    Scripted script = new Scripted();
    script.answerInvoke = false;
    try (FakeNode node = new FakeNode(script)) {
      GrpcRpcs rpcs = rpcsTo(node);
      Conversation conversation = within(rpcs.invokeStreaming(header(), TOKEN).answer());
      within(script.invoked);
      conversation.close();

      conversation.write(InvokeClientFrame.getDefaultInstance());

      assertFalse(within(script.invokeHalfClosed));
      assertFalse(script.invokeFrameAfterHeader.isDone());
      rpcs.close();
    }
  }
}
