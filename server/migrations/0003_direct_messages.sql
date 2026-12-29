CREATE TABLE conversations (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    kind text NOT NULL DEFAULT 'direct' CHECK (kind IN ('direct', 'group')),
    direct_low uuid REFERENCES users(id),
    direct_high uuid REFERENCES users(id),
    title text,
    last_sequence bigint NOT NULL DEFAULT 0 CHECK (last_sequence >= 0),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    UNIQUE (direct_low, direct_high),
    CHECK (
        (kind = 'direct' AND direct_low IS NOT NULL AND direct_high IS NOT NULL
            AND direct_low < direct_high AND title IS NULL)
        OR (kind = 'group' AND direct_low IS NULL AND direct_high IS NULL AND title IS NOT NULL)
    )
);

CREATE TABLE conversation_members (
    conversation_id uuid NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    user_id uuid NOT NULL REFERENCES users(id),
    joined_at timestamptz NOT NULL DEFAULT now(),
    delivered bigint NOT NULL DEFAULT 0,
    last_read bigint NOT NULL DEFAULT 0,
    PRIMARY KEY (conversation_id, user_id),
    CHECK (last_read >= 0 AND delivered >= last_read)
);
CREATE INDEX member_inbox ON conversation_members(user_id, conversation_id);

CREATE TABLE messages (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    conversation_id uuid NOT NULL,
    sender_id uuid NOT NULL,
    client_id text NOT NULL CHECK (char_length(client_id) BETWEEN 1 AND 128),
    sequence bigint NOT NULL CHECK (sequence > 0),
    body text NOT NULL CHECK (char_length(body) BETWEEN 1 AND 4000),
    sent_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    FOREIGN KEY (conversation_id, sender_id)
        REFERENCES conversation_members(conversation_id, user_id) ON DELETE CASCADE,
    UNIQUE (sender_id, client_id),
    UNIQUE (conversation_id, sequence)
);

CREATE VIEW message_details AS
SELECT m.id, m.conversation_id, m.sender_id, u.display_name AS sender_name,
       m.client_id, m.sequence, m.body AS text,
       floor(extract(epoch FROM m.sent_at) * 1000)::bigint AS sent_at,
       CASE WHEN progress.last_read >= m.sequence THEN 'read'
            WHEN progress.delivered >= m.sequence THEN 'delivered'
            ELSE 'sent' END AS status
FROM messages m
JOIN users u ON u.id = m.sender_id
CROSS JOIN LATERAL (
    SELECT min(other.last_read) AS last_read, min(other.delivered) AS delivered
    FROM conversation_members other
    WHERE other.conversation_id = m.conversation_id AND other.user_id <> m.sender_id
) progress;
