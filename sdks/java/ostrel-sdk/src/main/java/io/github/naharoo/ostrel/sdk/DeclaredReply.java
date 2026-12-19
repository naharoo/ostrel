package io.github.naharoo.ostrel.sdk;

/** An error an op declares, as the stub of its contract types it. */
public interface DeclaredReply {
  /**
   * The fully-qualified protobuf type of the error.
   *
   * @return the type name
   */
  String typeName();

  /**
   * The error encoded as the responder sends it.
   *
   * @return the serialised error
   */
  byte[] payload();
}
