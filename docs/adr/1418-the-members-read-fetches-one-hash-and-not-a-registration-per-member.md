# 1418. The members read fetches one hash and not a registration per member

- Status: Accepted. Amends [0058](0058-redis-contracts-nodes-and-membership.md)
- Date: 2026-12-27

## Context

Every dispatch reads the membership of its op (`members`). On Redis the script pruned the lapsed members, listed the rest and read the registration hash of each one for its credits and node. With 60 Responders on an op that is 60 `HMGET`s: the measurement of the milestone found the script at 65.5 % of the script time and 62.1 % of the commands of an admission. Its other commands (the range removal, the listing and one `ZCOUNT` per group) do not grow with the Responders.

The credits the read reports are not only advisory. A group that advertises none is dropped from the choice of a group, and a call that may not wait ends `OVERLOADED` when no group has credits. So a stored credit count that stops following the registration is a defect, not a skew.

## Decision

**The op keeps what the read reports beside its members.** A hash `member_info:{op}` holds, for each registration of the op, `advertised_credits`, the node and the lease end the entry was written for. Register and renew write it with the member and the same lease end; every removal of a member removes its entry, and the hash goes with the last member. The read fetches the hash with one `HGETALL` and the members with their scores, so its commands do not depend on the number of registrations.

**An entry is trusted only for the lease it was written for.** The member's score is the lease end, and every writer moves it. The read compares it with the lease end in the entry: when they differ, or the entry is missing or not of the shape `credits, node, lease end` (digits, text, digits), the registration is the source, as before (its group must match and its lease must hold), and the entry is rewritten. A build that renews the registration and the member and knows no entry therefore cannot make the read report credits it no longer advertises: its renewal moves the score and the entry is rejected. This holds with old and new nodes side by side. What it leans on is that a renewal moves the lease end, which two renewals of one registration at the same microsecond of the Backend's clock would not.

**The layout is 3, so a build that does not keep the entries is not meant to run.** An earlier build never removes an entry either, so entries of removed members would stay until the op's last member goes. Layout 3 makes a node of the earlier build refuse to start on a Backend at 3, and `ostrel migrate` moves layout 2 to 3 by rewriting the version alone: the hashes are derived and the read creates what is missing. The Postgres adapter records the new layout and changes no object; the memory adapter has no stored layout. The rollout order of the operations guide (the Job migrates, then the nodes are replaced) leaves the same window as the layout of the forwarded token: a node of the earlier build that is still running keeps its connection, may leave an entry of a member it removed, and cannot make the read report stale credits (above). Such leftovers are removed with the op's last member.

**Removal reaches the entry even when the registration hash is gone.** A registration hash expires natively at its lease end, before its sweep. `deregister` and a register of a reg id whose hash is gone used to skip the removal of its members, so the entry of an op could never be reached again. Both now read the group and ops recorded in `regs:membership`, which outlives the hash, and remove their members and entries before they unindex or overwrite it.

**What the read reports changes in one way.** A registration whose hash is lost while its lease holds counts for the rest of the lease, as an attempt whose call is gone counts in the running count ([1406](1406-a-claim-counts-a-groups-running-attempts-only-where-a-limit-asks-for-them.md)); the claim reads the registration itself. A lapsed member is dropped by the range removal before any entry is read, and its entry goes when the registration is swept.

## Consequences

The cost of the read is the same with one registration and with sixty (a test reads `INFO commandstats`). Register and renew cost one `HSET` more for each op. `cluster_counts`, which reads each registration for its own totals, is unchanged. The share of the read in an admission is measured again at the end of the milestone.
