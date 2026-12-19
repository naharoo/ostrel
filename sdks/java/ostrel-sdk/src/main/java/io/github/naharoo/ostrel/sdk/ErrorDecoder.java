package io.github.naharoo.ostrel.sdk;

import com.google.protobuf.InvalidProtocolBufferException;
import java.util.Optional;

/**
 * Reads the error an op declares from what the responder sent.
 *
 * @param <E> the errors the op declares
 */
@FunctionalInterface
public interface ErrorDecoder<E extends DeclaredReply> {
  /**
   * Decodes an error.
   *
   * @param typeName the protobuf type the responder named
   * @param payload the error as the responder encoded it
   * @return the error, or nothing when the op does not declare that type
   * @throws InvalidProtocolBufferException if the type is declared and the payload is not that type
   */
  Optional<E> decode(String typeName, byte[] payload) throws InvalidProtocolBufferException;
}
