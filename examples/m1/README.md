# The first milestone's demo

`just demo` runs it, and then the demo of the second milestone (`examples/m2/`). It starts a Redis container and three `ostrel serve` processes, pushes the example contracts
(`acme.orders.v1`, `acme.billing.v1`), starts a responder process that reaches the cluster through one node,
and calls through another:

1. a call of `acme.billing.v1.Invoices/Issue`, printed with its call id and its invoice;
2. `GetCall` on that call, which reads back its state and the result the cluster kept;
3. a second call, to a handler that never answers, which is cancelled while the handler runs;
4. the `ostrel_calls_total` counters of the three nodes, summed by outcome.

It needs Docker, and the toolchain of `rust-toolchain.toml`. `demo.rs` is the story, in order; the acceptance
tests of `crates/ostrel-e2e` hold the assertions.
