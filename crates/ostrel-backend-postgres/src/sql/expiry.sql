CREATE TABLE IF NOT EXISTS {schema}.expiry (
    kind text NOT NULL,
    subject text NOT NULL,
    due_at bigint NOT NULL,
    claim_id text,
    held_until bigint,
    PRIMARY KEY (kind, subject)
);
CREATE INDEX IF NOT EXISTS expiry_due ON {schema}.expiry (kind, due_at);
