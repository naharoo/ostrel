# The second milestone's demo

`just demo` runs it after the demo of the first milestone. It starts a Redis container and two `ostrel serve` processes with a lease of six seconds, pushes
the example contracts, and tells two stories:

1. an idempotent `AT_LEAST_ONCE` call, `Orders/Create` keyed by its order id, runs on a Responder that holds
   it. The Responder is killed, the lease of its attempt ends, the call is redelivered to a second Responder
   and ends `OK` once. The same key sent again is answered with the same result, and the second Responder's
   handler is not run again;
2. `Orders/Move` under an exact rate quota of one call, refilling one every ten seconds: the first call ends
   `OK`, the second is `THROTTLED` and the demo prints the `retry_after` it was told.

It needs Docker, and the toolchain of `rust-toolchain.toml`. The script orders every step on a condition (a
Responder's readiness, an event of its handler, the end of the call); the lease is real time, so the
redelivery takes about six seconds and each wait is a failure bound only. `demo.rs` is the story, in order;
the acceptance tests of `crates/ostrel-e2e` (`redelivery.rs`, `dedup.rs`, `quotas.rs`) hold the assertions,
on the manual clock. Like the first milestone's demo, the script itself is run by hand and by `just ci`.
