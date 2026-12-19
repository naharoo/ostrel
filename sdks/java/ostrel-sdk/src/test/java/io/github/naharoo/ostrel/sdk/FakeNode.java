package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.wire.GatewayGrpc;
import io.grpc.Attributes;
import io.grpc.ForwardingServerCall;
import io.grpc.Metadata;
import io.grpc.Server;
import io.grpc.ServerCall;
import io.grpc.ServerCallHandler;
import io.grpc.ServerInterceptor;
import io.grpc.ServerInterceptors;
import io.grpc.ServerTransportFilter;
import io.grpc.netty.NettyServerBuilder;
import java.io.IOException;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.util.List;
import java.util.concurrent.ConcurrentLinkedQueue;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;

/**
 * A node a test scripts: a real gRPC server of the Gateway service that remembers the metadata of
 * every rpc it was sent and how many connections it accepted.
 */
final class FakeNode implements AutoCloseable {
  /** The metadata one rpc arrived with. */
  record Arrived(String method, Metadata headers) {
    String header(String name) {
      return headers.get(Metadata.Key.of(name, Metadata.ASCII_STRING_MARSHALLER));
    }
  }

  private final ConcurrentLinkedQueue<Arrived> arrived = new ConcurrentLinkedQueue<>();
  private final AtomicInteger connections = new AtomicInteger();

  /** Whether the node answers the headers of a stream before the handler says anything. */
  volatile boolean earlyHeaders = true;

  private final Server server;

  FakeNode(GatewayGrpc.GatewayImplBase gateway) {
    ServerInterceptor remembering =
        new ServerInterceptor() {
          @Override
          public <ReqT, RespT> ServerCall.Listener<ReqT> interceptCall(
              ServerCall<ReqT, RespT> call, Metadata headers, ServerCallHandler<ReqT, RespT> next) {
            arrived.add(new Arrived(call.getMethodDescriptor().getBareMethodName(), headers));
            if (call.getMethodDescriptor().getType()
                != io.grpc.MethodDescriptor.MethodType.BIDI_STREAMING) {
              return next.startCall(call, headers);
            }
            // The node of Ostrel answers the headers of a stream as soon as it accepted it, before
            // any frame.
            ServerCall<ReqT, RespT> early =
                new ForwardingServerCall.SimpleForwardingServerCall<>(call) {
                  private boolean sent;

                  @Override
                  public void sendHeaders(Metadata responseHeaders) {
                    if (!sent) {
                      sent = true;
                      super.sendHeaders(responseHeaders);
                    }
                  }
                };
            if (earlyHeaders) {
              early.sendHeaders(new Metadata());
            }
            return next.startCall(early, headers);
          }
        };
    try {
      server =
          NettyServerBuilder.forAddress(new InetSocketAddress(InetAddress.getLoopbackAddress(), 0))
              .addTransportFilter(
                  new ServerTransportFilter() {
                    @Override
                    public Attributes transportReady(Attributes attributes) {
                      connections.incrementAndGet();
                      return attributes;
                    }
                  })
              .addService(ServerInterceptors.intercept(gateway, remembering))
              .build()
              .start();
    } catch (IOException unbound) {
      throw new AssertionError("the node could not bind", unbound);
    }
  }

  int port() {
    return server.getPort();
  }

  Endpoint endpoint() {
    return Endpoint.parse("http://127.0.0.1:" + port());
  }

  int connections() {
    return connections.get();
  }

  List<Arrived> arrived(String method) {
    return arrived.stream().filter(one -> one.method.equals(method)).toList();
  }

  @Override
  public void close() {
    server.shutdownNow();
    try {
      server.awaitTermination(10, TimeUnit.SECONDS);
    } catch (InterruptedException interrupted) {
      Thread.currentThread().interrupt();
    }
  }
}
