package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.wire.AttachClientFrame;
import io.github.naharoo.ostrel.sdk.wire.AttachHeader;
import io.github.naharoo.ostrel.sdk.wire.CallHeader;
import io.github.naharoo.ostrel.sdk.wire.CallStatus;
import io.github.naharoo.ostrel.sdk.wire.CancelRequest;
import io.github.naharoo.ostrel.sdk.wire.CancelResponse;
import io.github.naharoo.ostrel.sdk.wire.Detach;
import io.github.naharoo.ostrel.sdk.wire.GatewayGrpc;
import io.github.naharoo.ostrel.sdk.wire.GetCallRequest;
import io.github.naharoo.ostrel.sdk.wire.InvokeClientFrame;
import io.github.naharoo.ostrel.sdk.wire.SessionClientFrame;
import io.grpc.CallOptions;
import io.grpc.ClientCall;
import io.grpc.ManagedChannel;
import io.grpc.Metadata;
import io.grpc.MethodDescriptor;
import io.grpc.Status;
import io.grpc.netty.GrpcSslContexts;
import io.grpc.netty.NettyChannelBuilder;
import io.netty.channel.ChannelOption;
import io.netty.handler.ssl.SslContext;
import java.io.File;
import java.nio.file.Path;
import java.util.Optional;
import java.util.concurrent.CompletableFuture;
import java.util.function.Function;
import javax.net.ssl.SSLException;

/**
 * The rpcs of the Gateway service over the connections of one client. Each carries the caller's
 * access token, the SDK it comes from and the features it uses, which a gateway listener asks of
 * every rpc, and each is traced so that what its stream showed can tell a request never written.
 */
@SuppressWarnings("FutureReturnValueIgnored")
final class GrpcRpcs implements Rpcs, AutoCloseable {
  private static final Metadata.Key<String> AUTHORIZATION =
      Metadata.Key.of("authorization", Metadata.ASCII_STRING_MARSHALLER);
  private static final Metadata.Key<String> SDK =
      Metadata.Key.of("ostrel-sdk", Metadata.ASCII_STRING_MARSHALLER);
  private static final Metadata.Key<String> CAPABILITIES =
      Metadata.Key.of("ostrel-capabilities", Metadata.ASCII_STRING_MARSHALLER);

  private final ConnectionPool pool;

  private GrpcRpcs(ConnectionPool pool) {
    this.pool = pool;
  }

  static GrpcRpcs over(ConnectionPool pool) {
    return new GrpcRpcs(pool);
  }

  /**
   * A channel to {@code endpoint}, which is one connection that retries nothing: the SDK decides
   * what is sent again, and a transparent retry of the library would send a request twice behind
   * its back.
   */
  static ManagedChannel dial(Endpoint endpoint, Optional<Path> authority, Bounds bounds) {
    NettyChannelBuilder channel =
        NettyChannelBuilder.forAddress(endpoint.host(), endpoint.port())
            .disableRetry()
            .maxInboundMessageSize(bounds.maxDecodingMessageBytes())
            .withOption(
                ChannelOption.CONNECT_TIMEOUT_MILLIS,
                (int) Math.min(Integer.MAX_VALUE, bounds.connect().toMillis()));
    if (!endpoint.isTls()) {
      return channel.usePlaintext().build();
    }
    if (authority.isEmpty()) {
      return channel.useTransportSecurity().build();
    }
    try {
      SslContext trusting =
          GrpcSslContexts.forClient().trustManager(new File(authority.get().toString())).build();
      return channel.sslContext(trusting).build();
    } catch (SSLException | IllegalArgumentException unusable) {
      throw new IllegalStateException(
          "the certificate authority in `"
              + authority.get()
              + "` cannot verify a gateway: "
              + unusable.getMessage(),
          unusable);
    }
  }

  /** Opens the {@code Invoke} stream of a call with its header. */
  @Override
  public Asking<Conversation> invoke(
      CallHeader header, AccessToken token, Following following, Link link) {
    ConnectionPool.Lease lease = link == Link.FRESH ? pool.fresh() : pool.shared();
    return stream(
        GatewayGrpc.getInvokeMethod(),
        lease,
        token,
        Capabilities.forCall(following),
        InvokeClientFrame.newBuilder().setHeader(header).build(),
        opened ->
            new Conversation(
                opened.inbound::next,
                () -> {
                  opened.call.sendMessage(
                      InvokeClientFrame.newBuilder()
                          .setDetach(Detach.getDefaultInstance())
                          .build());
                },
                () -> opened.call.cancel("the caller stopped reading the call", null),
                lease.generation()));
  }

  /** Opens the {@code Invoke} stream of a streaming call with its header. */
  @Override
  public Asking<Conversation> invokeStreaming(CallHeader header, AccessToken token) {
    ConnectionPool.Lease lease = pool.shared();
    return stream(
        GatewayGrpc.getInvokeMethod(),
        lease,
        token,
        Capabilities.STREAMING_CALL,
        InvokeClientFrame.newBuilder().setHeader(header).build(),
        opened ->
            new Conversation(
                opened.inbound::next,
                () -> {
                  throw new UnsupportedOperationException(
                      "a streaming call is ended, never detached from");
                },
                () -> opened.call.cancel("the caller stopped reading the call", null),
                lease.generation(),
                frame -> {
                  synchronized (opened.call) {
                    try {
                      opened.call.sendMessage(frame);
                    } catch (IllegalStateException cancelled) {
                      // The call was cancelled, so the frame has no stream to go to.
                    }
                  }
                }));
  }

  /** Opens the {@code Attach} stream of a call with its header. */
  @Override
  public Asking<Conversation> attach(AttachHeader header, AccessToken token, Following following) {
    ConnectionPool.Lease lease = pool.shared();
    return stream(
        GatewayGrpc.getAttachMethod(),
        lease,
        token,
        Capabilities.forCall(following),
        AttachClientFrame.newBuilder().setHeader(header).build(),
        opened ->
            new Conversation(
                opened.inbound::next,
                () -> {
                  opened.call.sendMessage(
                      AttachClientFrame.newBuilder()
                          .setDetach(Detach.getDefaultInstance())
                          .build());
                },
                () -> opened.call.cancel("the caller stopped reading the call", null),
                lease.generation()));
  }

  /** Opens the {@code Session} of a responder with its {@code Hello}. */
  @Override
  public Asking<SessionStream> session(SessionClientFrame hello, AccessToken token) {
    ConnectionPool.Lease lease = pool.shared();
    return stream(
        GatewayGrpc.getSessionMethod(),
        lease,
        token,
        Capabilities.responderHeader(),
        hello,
        opened -> new SessionStream(opened.inbound, opened.call));
  }

  /** Asks that the call the request selects stop. */
  @Override
  public Asking<CallStatus> cancel(CancelRequest request, AccessToken token) {
    return unary(
        GatewayGrpc.getCancelMethod(),
        request,
        token,
        (CancelResponse answer) ->
            answer.hasStatus() ? Optional.of(answer.getStatus()) : Optional.empty(),
        "a cancel answered no call status");
  }

  /** Reads where the call the request names stands. */
  @Override
  public Asking<CallStatus> callStatus(GetCallRequest request, AccessToken token) {
    return unary(
        GatewayGrpc.getGetCallMethod(),
        request,
        token,
        Optional::of,
        "a status read answered no call status");
  }

  /** Gives up the shared connection if it is the one that failed. */
  @Override
  public void abandon(Optional<Generation> failed) {
    pool.abandon(failed);
  }

  @Override
  public void close() {
    pool.close();
  }

  private record Opened<Req, Resp>(ClientCall<Req, Resp> call, Inbound<Resp> inbound) {}

  private <Req, Resp, Out> Asking<Out> stream(
      MethodDescriptor<Req, Resp> method,
      ConnectionPool.Lease lease,
      AccessToken token,
      String capabilities,
      Req first,
      Function<Opened<Req, Resp>, Out> made) {
    StreamFacts facts = new StreamFacts();
    CompletableFuture<Out> answer = new CompletableFuture<>();
    Optional<Metadata> metadata = metadata(token, capabilities);
    if (metadata.isEmpty()) {
      lease.release();
      answer.completeExceptionally(new RpcStatusException(unwritableToken()));
      return new Asking<>(answer, facts.headersWrittenSignal(), lease.generation());
    }
    Inbound<Resp> inbound = new Inbound<>(facts, lease::release);
    ClientCall<Req, Resp> call =
        lease
            .channel()
            .newCall(method, CallOptions.DEFAULT.withStreamTracerFactory(facts.factory()));
    inbound.startedOn(call);
    answer.whenComplete((value, failure) -> {
      if (answer.isCancelled()) {
        call.cancel("the caller stopped waiting for an answer", null);
      }
    });
    call.start(inbound, metadata.get());
    call.sendMessage(first);
    inbound
        .opened()
        .whenComplete((opened, failure) -> {
          if (failure != null) {
            answer.completeExceptionally(failure);
          } else {
            answer.complete(made.apply(new Opened<>(call, inbound)));
          }
        });
    return new Asking<>(answer, facts.headersWrittenSignal(), lease.generation());
  }

  private <Req, Resp, Out> Asking<Out> unary(
      MethodDescriptor<Req, Resp> method,
      Req request,
      AccessToken token,
      Function<Resp, Optional<Out>> read,
      String empty) {
    ConnectionPool.Lease lease = pool.shared();
    StreamFacts facts = new StreamFacts();
    CompletableFuture<Out> answer = new CompletableFuture<>();
    Optional<Metadata> metadata = metadata(token, Capabilities.forCall(Following.RESULT));
    if (metadata.isEmpty()) {
      answer.completeExceptionally(new RpcStatusException(unwritableToken()));
      return new Asking<>(answer, facts.headersWrittenSignal(), lease.generation());
    }
    ClientCall<Req, Resp> call =
        lease
            .channel()
            .newCall(method, CallOptions.DEFAULT.withStreamTracerFactory(facts.factory()));
    call.start(
        new ClientCall.Listener<Resp>() {
          private Resp message;

          @Override
          public void onMessage(Resp message) {
            this.message = message;
          }

          @Override
          public void onClose(Status status, Metadata trailers) {
            RpcStatus ended = facts.statusOf(status);
            if (!status.isOk()) {
              answer.completeExceptionally(new RpcStatusException(ended));
              return;
            }
            Optional<Out> out = message == null ? Optional.empty() : read.apply(message);
            if (out.isPresent()) {
              answer.complete(out.get());
            } else {
              answer.completeExceptionally(
                  new RpcStatusException(new RpcStatus(RpcCode.INTERNAL, empty, true, false)));
            }
          }
        },
        metadata.get());
    call.sendMessage(request);
    call.halfClose();
    call.request(1);
    return new Asking<>(answer, facts.headersWrittenSignal(), lease.generation());
  }

  private static Optional<Metadata> metadata(AccessToken token, String capabilities) {
    String value = token.expose();
    for (int index = 0; index < value.length(); index++) {
      char character = value.charAt(index);
      if (character < 0x20 || character > 0x7e) {
        return Optional.empty();
      }
    }
    Metadata metadata = new Metadata();
    metadata.put(AUTHORIZATION, "Bearer " + value);
    metadata.put(SDK, SdkIdentity.header());
    metadata.put(CAPABILITIES, capabilities);
    return Optional.of(metadata);
  }

  private static RpcStatus unwritableToken() {
    return new RpcStatus(
        RpcCode.INVALID_ARGUMENT, "the access token is no metadata value", false, true);
  }
}
