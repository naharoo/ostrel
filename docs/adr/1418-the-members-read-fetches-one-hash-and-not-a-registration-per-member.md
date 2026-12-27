# 1418. The members read fetches one hash and not a registration per member

- Status: Accepted. Amends [0058](0058-redis-contracts-nodes-and-membership.md)
- Date: 2026-12-27

## Context

Every dispatch reads the membership of its op (`members`). On Redis the script pruned the lapsed members, listed the rest and read the registration hash of each one for its credits and node. With 60 Responders on an op that is 60 `HMGET`s: the measurement of the milestone found the script at 65.5 % of the script time and 62.1 % of the commands of an admission. Its other commands (the range removal, the listing and one `ZCOUNT` per group) do not grow with the Responders.

## Decision

**The op keeps what the read reports beside its members.** A hash `member_info:{op}` holds, for each registration of the op, its advertised credits and its node. Register and renew write it with the member; every removal of a member removes its entry, and the hash goes with the last member. The read fetches the hash with one `HGETALL`, so its commands no longer depend on the number of registrations.

**The registration stays the source.** A member whose entry is missing, as one written before this change is, is read from its registration exactly as before (the group must match and the lease must hold) and its entry is written back. So no migration and no new layout version are needed: the hash is derived, and a node of the earlier build that renews a registration only leaves its entry for the next read to repair.

**Nothing a guarantee rests on changes.** The read stays advisory: credits and running attempts feed the choice of a group and are never a limit, and the claim reads the registration itself. A registration whose hash is lost while its lease holds now counts for the rest of the lease, as an attempt whose call is gone counts in the running count ([1406](1406-a-claim-counts-a-groups-running-attempts-only-where-a-limit-asks-for-them.md)); a lapsed member's entry stays until the sweep of its registration removes it and is never read before then.

## Consequences

The cost of the read is the same with one registration and with sixty (a test reads `INFO commandstats`). A write of register and renew costs one `HSET` more for each op. `cluster_counts`, which reads each registration for its own totals, is unchanged. The share of the read in an admission is measured again at the end of the milestone.
