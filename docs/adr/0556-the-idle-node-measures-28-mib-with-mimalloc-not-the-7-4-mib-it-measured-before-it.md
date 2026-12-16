# 0556. The idle node measures 28 MiB with mimalloc, not the 7.4 MiB it measured before it

- Status: Accepted. Amends [0546](0546-the-musl-release-binary-allocates-with-mimalloc-because-musls-own-allocator-costs-it-half-or-more-of-its-throughput.md)
- Date: 2026-12-16

## Context

The idle numbers of the guide and of the benchmark were taken in the first stage of M6, before the musl binary was given
`mimalloc`, and the guide presented them as the release image's.

## Decision

The release image was measured again with the method of `scripts/idle-measure.sh`, twice, and the previous image once as a
control: 28.0 to 30.4 MiB of resident memory with `mimalloc` against 7.2 to 7.6 MiB without it, at the same 0.3 % of one CPU.
The allocator is kept: its decision rests on the throughput it gives under load, which this does not weigh against. The guide
and `docs/benchmarks/m6.md` carry the new numbers and say that about 21 MiB of them is the allocator.

## Consequences

The example manifests ask for 128 Mi and limit at 512 Mi, which an idle node at 28 MiB fits. A deployment that packs many small
nodes should count 30 MiB each before any call. Whether a smaller allocator arena (mimalloc's reservation options) lowers
the idle cost without costing throughput is not measured.
