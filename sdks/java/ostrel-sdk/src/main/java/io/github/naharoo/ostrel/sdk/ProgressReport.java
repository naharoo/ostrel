package io.github.naharoo.ostrel.sdk;

import java.time.Instant;
import java.util.Optional;

/**
 * What a call's responder reported about how far it is.
 *
 * @param percent how far the call is, from 0 to 100, if the responder said
 * @param message what the responder said
 * @param at when the node recorded the report, if it said
 */
public record ProgressReport(Optional<Integer> percent, String message, Optional<Instant> at) {}
