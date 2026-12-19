package io.github.naharoo.ostrel.sdk;

import java.time.Duration;

/** Why a call's stream carries no more frames, with no outcome of the call on it. */
sealed interface StreamBroken {
  String message();

  /** The gateway ended the stream with a status. */
  record Rpc(RpcCode code, String detail) implements StreamBroken {
    @Override
    public String message() {
      return "the gateway ended the call's stream " + code + ": " + detail;
    }
  }

  /**
   * No byte of the request could have reached a node, which is proved, not presumed: the call
   * cannot have run.
   *
   * @param code what the rpc ended with
   * @param detail what the transport said
   */
  record NeverWritten(RpcCode code, String detail) implements StreamBroken {
    @Override
    public String message() {
      return "no byte of the request was written, the rpc ended " + code + ": " + detail;
    }
  }

  /** A node accepted the connection and answered nothing within the bound of an attempt. */
  record NoNodeAnswered() implements StreamBroken {
    @Override
    public String message() {
      return "no node answered within the time an attempt is given";
    }
  }

  /** The stream closed without a final frame. */
  record Closed() implements StreamBroken {
    @Override
    public String message() {
      return "the gateway closed the call's stream without a final frame";
    }
  }

  /** The stream carried no frame for as long as three keepalives. */
  record Silent(Duration withoutAFrame) implements StreamBroken {
    @Override
    public String message() {
      return "the call's stream carried no frame for "
          + withoutAFrame.toSeconds()
          + "s, so the gateway serving it is gone";
    }
  }

  /** The node serving the call moved it elsewhere. */
  record Moved(String reason) implements StreamBroken {
    @Override
    public String message() {
      return "the node serving the call moved it elsewhere: " + reason;
    }
  }
}
