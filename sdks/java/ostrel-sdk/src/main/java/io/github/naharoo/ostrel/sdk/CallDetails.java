package io.github.naharoo.ostrel.sdk;

import java.time.Instant;
import java.util.List;
import java.util.Optional;
import java.util.SortedMap;

/**
 * Everything the invocation told the runtime about the call, besides the request.
 *
 * @param attempt the attempt
 * @param op the op invoked
 * @param deadline when the call ends, or the attempt if that is sooner
 * @param attemptDeadline when the attempt ends by its op's attempt timeout
 * @param declaredErrors the protobuf names of the errors the op declares
 * @param requestType the protobuf name of the request
 * @param responseType the protobuf name of the response
 * @param idempotencyKey the key of the call
 * @param metadata the metadata of the call
 * @param client the client that made the call
 * @param user the end user the call is made for
 * @param tenant the tenant, empty for none
 * @param forwardedToken the token of the end user, for an op that forwards it
 * @param trace the trace the handler runs in
 */
record CallDetails(
    AttemptKey attempt,
    OpId op,
    Instant deadline,
    Optional<Instant> attemptDeadline,
    List<String> declaredErrors,
    String requestType,
    String responseType,
    Optional<String> idempotencyKey,
    SortedMap<String, String> metadata,
    Identity client,
    Optional<Identity> user,
    String tenant,
    Optional<ForwardedToken> forwardedToken,
    HandlerTrace trace) {}
