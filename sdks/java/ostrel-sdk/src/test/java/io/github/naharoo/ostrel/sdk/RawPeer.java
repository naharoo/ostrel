package io.github.naharoo.ostrel.sdk;

import io.netty.bootstrap.ServerBootstrap;
import io.netty.buffer.Unpooled;
import io.netty.channel.ChannelHandlerContext;
import io.netty.channel.ChannelInboundHandlerAdapter;
import io.netty.channel.ChannelInitializer;
import io.netty.channel.EventLoopGroup;
import io.netty.channel.MultiThreadIoEventLoopGroup;
import io.netty.channel.nio.NioIoHandler;
import io.netty.channel.socket.SocketChannel;
import io.netty.channel.socket.nio.NioServerSocketChannel;
import io.netty.handler.codec.http2.DefaultHttp2DataFrame;
import io.netty.handler.codec.http2.DefaultHttp2Headers;
import io.netty.handler.codec.http2.DefaultHttp2HeadersFrame;
import io.netty.handler.codec.http2.DefaultHttp2ResetFrame;
import io.netty.handler.codec.http2.Http2Error;
import io.netty.handler.codec.http2.Http2FrameCodec;
import io.netty.handler.codec.http2.Http2FrameCodecBuilder;
import io.netty.handler.codec.http2.Http2Headers;
import io.netty.handler.codec.http2.Http2HeadersFrame;
import io.netty.handler.codec.http2.Http2MultiplexHandler;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;

/**
 * An HTTP/2 peer that does what a test tells it to with each stream a client opens, so that a test
 * can break a connection in ways a gRPC server never would. It counts the connections it accepted
 * and the streams it read the headers of.
 */
@SuppressWarnings("FutureReturnValueIgnored")
final class RawPeer implements AutoCloseable {
  /** What the peer does when it has read the headers of a stream. */
  @FunctionalInterface
  interface Behaviour {
    void onStream(ChannelHandlerContext stream, Http2Headers headers);
  }

  private final AtomicInteger connections = new AtomicInteger();
  private final AtomicInteger streams = new AtomicInteger();
  private final EventLoopGroup group =
      new MultiThreadIoEventLoopGroup(1, NioIoHandler.newFactory());
  private final io.netty.channel.Channel listener;

  RawPeer(Behaviour behaviour) {
    try {
      listener =
          new ServerBootstrap()
              .group(group)
              .channel(NioServerSocketChannel.class)
              .childHandler(
                  new ChannelInitializer<SocketChannel>() {
                    @Override
                    protected void initChannel(SocketChannel connection) {
                      connections.incrementAndGet();
                      connection.pipeline().addLast(Http2FrameCodecBuilder.forServer().build());
                      connection
                          .pipeline()
                          .addLast(
                              new Http2MultiplexHandler(
                                  new ChannelInitializer<io.netty.channel.Channel>() {
                                    @Override
                                    protected void initChannel(io.netty.channel.Channel stream) {
                                      stream
                                          .pipeline()
                                          .addLast(new ReadHeaders(behaviour, streams));
                                    }
                                  }));
                    }
                  })
              .bind(new InetSocketAddress(InetAddress.getLoopbackAddress(), 0))
              .sync()
              .channel();
    } catch (InterruptedException interrupted) {
      Thread.currentThread().interrupt();
      throw new AssertionError("interrupted while the peer started", interrupted);
    }
  }

  private static final class ReadHeaders extends ChannelInboundHandlerAdapter {
    private final Behaviour behaviour;
    private final AtomicInteger streams;

    ReadHeaders(Behaviour behaviour, AtomicInteger streams) {
      this.behaviour = behaviour;
      this.streams = streams;
    }

    @Override
    public void channelRead(ChannelHandlerContext stream, Object message) {
      if (message instanceof Http2HeadersFrame frame) {
        streams.incrementAndGet();
        behaviour.onStream(stream, frame.headers());
      }
    }
  }

  int port() {
    return ((InetSocketAddress) listener.localAddress()).getPort();
  }

  int connections() {
    return connections.get();
  }

  int streams() {
    return streams.get();
  }

  @Override
  public void close() {
    try {
      listener.close().sync();
      group.shutdownGracefully(0, 5, TimeUnit.SECONDS).sync();
    } catch (InterruptedException interrupted) {
      Thread.currentThread().interrupt();
    }
  }

  /** Resets the stream {@code REFUSED_STREAM}, as a node at its stream limit does. */
  static Behaviour refuseStream() {
    return (stream, headers) ->
        stream.writeAndFlush(new DefaultHttp2ResetFrame(Http2Error.REFUSED_STREAM));
  }

  /** Closes the connection once the headers of a stream are read. */
  static Behaviour closeConnection() {
    return (stream, headers) -> stream.channel().parent().close();
  }

  /** Sends a {@code GOAWAY} that names no stream as processed, and keeps the stream open. */
  static Behaviour goAwayProcessingNothing() {
    return (stream, headers) -> {
      io.netty.channel.Channel connection = stream.channel().parent();
      ChannelHandlerContext codec = connection.pipeline().context(Http2FrameCodec.class);
      ((Http2FrameCodec) codec.handler())
          .encoder()
          .writeGoAway(
              codec, 0, Http2Error.NO_ERROR.code(), Unpooled.EMPTY_BUFFER, codec.newPromise());
      codec.flush();
    };
  }

  /** Answers with a status in the trailers alone, as a gateway refusing an rpc does. */
  static Behaviour trailersOnly(int grpcStatus, String message) {
    return (stream, headers) ->
        stream.writeAndFlush(
            new DefaultHttp2HeadersFrame(
                new DefaultHttp2Headers()
                    .status("200")
                    .set("content-type", "application/grpc")
                    .set("grpc-status", Integer.toString(grpcStatus))
                    .set("grpc-message", message),
                true));
  }

  /** Sends the response headers and then resets the stream {@code REFUSED_STREAM}. */
  static Behaviour answerThenRefuseStream() {
    return (stream, headers) -> {
      stream.write(
          new DefaultHttp2HeadersFrame(
              new DefaultHttp2Headers().status("200").set("content-type", "application/grpc"),
              false));
      stream.writeAndFlush(new DefaultHttp2ResetFrame(Http2Error.REFUSED_STREAM));
    };
  }

  /** Answers a unary rpc with an empty message and the status {@code OK}. */
  static Behaviour answerEmpty() {
    return (stream, headers) -> {
      stream.write(
          new DefaultHttp2HeadersFrame(
              new DefaultHttp2Headers().status("200").set("content-type", "application/grpc"),
              false));
      stream.write(
          new DefaultHttp2DataFrame(Unpooled.wrappedBuffer(new byte[] {0, 0, 0, 0, 0}), false));
      stream.writeAndFlush(
          new DefaultHttp2HeadersFrame(new DefaultHttp2Headers().set("grpc-status", "0"), true));
    };
  }

  /**
   * Answers with the response headers, every message and a failing status in a single write, so
   * that the client gets all of them at once.
   */
  static Behaviour messagesAndStatusInOneWrite(int grpcStatus, String detail, byte[]... messages) {
    return (stream, headers) -> {
      stream.write(
          new DefaultHttp2HeadersFrame(
              new DefaultHttp2Headers().status("200").set("content-type", "application/grpc"),
              false));
      for (byte[] message : messages) {
        byte[] framed = new byte[5 + message.length];
        java.nio.ByteBuffer.wrap(framed).put((byte) 0).putInt(message.length).put(message);
        stream.write(new DefaultHttp2DataFrame(Unpooled.wrappedBuffer(framed), false));
      }
      stream.writeAndFlush(
          new DefaultHttp2HeadersFrame(
              new DefaultHttp2Headers()
                  .set("grpc-status", Integer.toString(grpcStatus))
                  .set("grpc-message", detail),
              true));
    };
  }

  /** Does nothing with the stream: it stays open until the client or the test ends it. */
  static Behaviour hold() {
    return (stream, headers) -> {};
  }
}
