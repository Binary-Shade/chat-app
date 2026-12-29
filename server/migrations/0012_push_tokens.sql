-- Where to alert a phone. A token lasts as long as the session that registered it.
CREATE TABLE push_tokens (
    token text PRIMARY KEY CHECK (char_length(token) BETWEEN 1 AND 4096),
    session_hash bytea NOT NULL REFERENCES sessions(token_hash) ON DELETE CASCADE,
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX push_tokens_by_session ON push_tokens(session_hash);
