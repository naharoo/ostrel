# 0651. The NodePort that went unanswered was the IPv6 address of the kind node, and not a stale endpoint

- Status: Accepted
- Date: 2026-12-18

## Context

In two of 13 `kind` runs without the `preStop` hook, a Responder's third attempt to open its Session after a
`GoAway` was neither answered nor refused until its bound ended it. The cause was inferred (a rule that still sends
the connection to an endpoint that is gone), not seen: the node had no connection tracking file and no packet capture
was taken. The plan asked for the capture, with the recommendation that the gap is outside the product.

## Decision

- `scripts/kind-acceptance.sh` takes `CAPTURE=1`: while the nodes restart, a container on the network namespace of the
  `kind` node records the packets of the data NodePort and of the node port (`tcpdump`) and every event of the
  connection tracking (`conntrack -E`), into `capture/`. The kernel of the Docker host tracked connections here.
- Three runs were captured, one on Kubernetes 1.36 and two more, 33 connections to the NodePort in each series of
  eleven: every one made to the IPv4 address of the node reached `ESTABLISHED`; every one made to its IPv6 address
  (the docker network `kind` has IPv6) stayed `SYN_SENT [UNREPLIED]` until it was dropped. `kube-proxy` programs the
  NodePort for IPv4 only, so an IPv6 SYN to it is dropped and not refused.
- The helper dials the node by its name, which resolves to both addresses, and the SDK's dialer tries the addresses
  of a host one after another under one bound. A run whose resolution puts the IPv6 address first spends the bound
  there. That is the 2 in 13: not a stale endpoint of a rolling restart, which the capture shows no sign of.
- Nothing changes in the product for this finding. The SDK's dialer is the row *One dead address of a host uses the
  whole connect bound*, which this is the first sight of in a real run.

## Consequences

- The row of the NodePort is rewritten as the dialer's, with the counts.
- The capture stays in the script, off unless asked, for the next time a connect goes unanswered.
