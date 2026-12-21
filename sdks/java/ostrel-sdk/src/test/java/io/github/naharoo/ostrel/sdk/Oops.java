package io.github.naharoo.ostrel.sdk;

import com.google.protobuf.InvalidProtocolBufferException;
import com.google.protobuf.StringValue;
import java.util.Optional;

/** The one error the test ops declare. */
record Oops(String text) implements DeclaredReply {
  static final String TYPE = "test.Oops";

  static Optional<Oops> decode(String typeName, byte[] payload)
      throws InvalidProtocolBufferException {
    if (!typeName.equals(TYPE)) {
      return Optional.empty();
    }
    return Optional.of(new Oops(StringValue.parseFrom(payload).getValue()));
  }

  @Override
  public String typeName() {
    return TYPE;
  }

  @Override
  public byte[] payload() {
    return StringValue.of(text).toByteArray();
  }
}
