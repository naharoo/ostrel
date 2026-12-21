package io.github.naharoo.ostrel.sdk;

import java.util.OptionalInt;

/**
 * What a handler reported about how far it is.
 *
 * @param percent how far, from 0 to 100, when the handler said
 * @param message what it is doing
 */
record Progress(OptionalInt percent, String message) {}
