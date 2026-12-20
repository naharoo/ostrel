# ostrel-sdk

The Rust SDK of [Ostrel](https://github.com/naharoo/ostrel), an RPC gateway: a `Client` that calls operations by
name and survives broken connections, and a responder that serves them in groups. The typed clients and handler
traits come from `ostrel-codegen`.

Its version is the version of the `ostrel` binary it is released with; the node refuses an SDK older than its
support window.

Licensed under the Apache License 2.0.
