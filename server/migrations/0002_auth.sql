ALTER TABLE users RENAME COLUMN avatar_url TO avatar_key;
ALTER TABLE users ADD COLUMN notifications_enabled boolean NOT NULL DEFAULT true;

-- Outstanding tickets from before session binding must expire.
DELETE FROM ws_tickets;
ALTER TABLE ws_tickets ADD COLUMN session_hash bytea NOT NULL REFERENCES sessions(token_hash) ON DELETE CASCADE;
CREATE INDEX ws_ticket_expiry ON ws_tickets(expires_at);

CREATE TABLE auth_limits (
    bucket bytea PRIMARY KEY,
    attempts integer NOT NULL,
    until_at timestamptz NOT NULL
);
CREATE INDEX auth_limit_expiry ON auth_limits(until_at);
