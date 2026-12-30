-- A deleted account keeps an empty row, so that chats it was in stay whole.
ALTER TABLE users ADD COLUMN deleted_at timestamptz;

CREATE TABLE blocks (
    blocker_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    blocked_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (blocker_id, blocked_id),
    CHECK (blocker_id <> blocked_id)
);
CREATE INDEX blocks_by_blocked ON blocks(blocked_id, blocker_id);

-- Whether either of two people has blocked the other.
CREATE FUNCTION blocked_between(one uuid, other uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT EXISTS(SELECT 1 FROM blocks
        WHERE (blocker_id=one AND blocked_id=other) OR (blocker_id=other AND blocked_id=one))
$$;

-- `excerpt` keeps what was said even if its sender later deletes it.
CREATE TABLE reports (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    reporter_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    reported_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    message_id uuid,
    excerpt text,
    reason text NOT NULL CHECK (char_length(reason) BETWEEN 1 AND 500),
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX reports_by_reporter ON reports(reporter_id, created_at);
