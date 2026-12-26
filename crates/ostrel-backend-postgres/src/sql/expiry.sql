CREATE TABLE IF NOT EXISTS {schema}.expiry (
    kind text NOT NULL,
    subject text NOT NULL,
    due_at bigint NOT NULL,
    claim_id text,
    held_until bigint,
    PRIMARY KEY (kind, subject)
);
CREATE INDEX IF NOT EXISTS expiry_due ON {schema}.expiry (kind, due_at);

-- The claims of expired entries a reaper may send again or give up, kept while their hold lasts: the batch and the
-- hold they were made with, so that a repeat with others is refused, and when the hold ends.
CREATE TABLE IF NOT EXISTS {schema}.expiry_claims (
    kind text NOT NULL,
    claim_id text NOT NULL,
    batch bigint NOT NULL,
    claim_ttl bigint NOT NULL,
    hidden_until bigint NOT NULL,
    PRIMARY KEY (kind, claim_id)
);
CREATE INDEX IF NOT EXISTS expiry_claims_lapsing ON {schema}.expiry_claims (kind, hidden_until);
