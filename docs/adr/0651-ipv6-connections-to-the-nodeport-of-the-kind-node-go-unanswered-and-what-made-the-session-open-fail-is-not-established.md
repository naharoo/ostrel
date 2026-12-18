# 0651. IPv6 connections to the NodePort of the kind node go unanswered, and what made the Session open fail is not established

- Status: Accepted. Its dialer impact is resolved by [0741](0741-the-addresses-of-a-host-share-the-connect-bound-in-turn.md)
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
- Three runs were captured, all on Kubernetes 1.36 and all with the `httpGet` `preStop` hook applied; all three
  passed. In each, eleven connections to the NodePort of each address family were made: every one to the IPv4
  address of the node reached `ESTABLISHED` (33 of 33), and every one to its IPv6 address (the docker network
  `kind` has IPv6) stayed `SYN_SENT [UNREPLIED]` until it was dropped (33 of 33). That is the finding: an IPv6
  connection to the NodePort of a `kind` node goes unanswered.
- What the finding does not establish:
  - **The mechanism.** A NodePort programmed for IPv4 only would be answered with a reset by a kernel with no rule and
    no listener for that address, not left silent; a drop needs a rule that drops, and the capture identifies none.
  - **That it is what failed the two runs.** Those runs had no hook and the captured runs had it; nothing shows the
    original symptom happened during a capture. The dialer tries the addresses of a host in turn under one bound, so
    if the IPv6 address came first and its SYN were dropped, every dial of a run would spend the whole bound there
    and none would reach IPv4, which does not fit eleven IPv4 connections established in each run. A reading that
    fits the data as well: IPv4 is refused while the Service has no ready endpoint (`kube-proxy` rejects a
    connection to a Service with no endpoint), and the dialer then falls through to the IPv6 address, where the
    SYN is dropped. That ties the symptom to the rolling restart. Neither reading is confirmed.
  - **Anything about CI's runner.** The captures were taken on a developer's Docker VM, and the files were not kept.
- Nothing changes in the product for this finding. The SDK's dialer is the row *One dead address of a host uses the
  whole connect bound*, which carries this finding.

## Consequences

- The row of the dialer records the finding with these limits and no conclusion about the rollout.
- The capture stays in the script, off unless asked, for the next time a connect goes unanswered; a capture of a run
  that fails, with the `preStop` hook applied, is what would settle which reading is true.
