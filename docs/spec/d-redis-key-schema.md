# Appendix D — Redis key schema

§21.3 is the complete normative key list, including the keys and fields added where the original schema was silent (`regs`, `reg:{reg_id}` `lease_ttl`, the expiry id format), marked [SD]. Every key starts with `key_prefix`. Layout version for v1: `1`. `migrate` writes `meta:layout` and loads scripts; future layouts must provide forward migrations and keep nodes of layout N−1 working during a rollout or refuse to start with a clear message.
