package io.github.naharoo.ostrel.sdk;

import com.google.protobuf.ByteString;
import java.time.Duration;
import java.util.Optional;

/**
 * An invocation of the node, read.
 *
 * @param regId the registration the attempt was claimed through
 * @param op the op invoked
 * @param payload the request of a unary op or a request-stream, the first item of a stream the
 *     caller sent, or nothing
 * @param timeLeft what the attempt has left, when the node could say
 * @param stream the channels, empty for a unary op
 * @param details what the node said of the call
 */
record Invoked(
    RegId regId,
    OpId op,
    ByteString payload,
    Optional<Duration> timeLeft,
    Optional<StreamStart> stream,
    CallDetails details) {}
