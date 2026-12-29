CREATE TABLE media (
    id uuid PRIMARY KEY,
    owner_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    width integer NOT NULL CHECK (width BETWEEN 1 AND 1600),
    height integer NOT NULL CHECK (height BETWEEN 1 AND 1600),
    sha256 bytea NOT NULL,
    byte_length integer NOT NULL CHECK (byte_length BETWEEN 1 AND 15000000),
    data bytea NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE(owner_id, sha256)
);

ALTER TABLE messages
    ADD COLUMN media_id uuid REFERENCES media(id) ON DELETE RESTRICT,
    DROP CONSTRAINT messages_body_check,
    ADD CONSTRAINT message_text_or_media CHECK (
        (media_id IS NULL AND char_length(body) BETWEEN 1 AND 4000)
        OR (media_id IS NOT NULL AND char_length(body) BETWEEN 0 AND 4000)
    );

DROP VIEW messages_with_reactions;
DROP VIEW message_details;

CREATE VIEW message_details AS
SELECT m.id, m.conversation_id, m.sender_id, u.display_name AS sender_name,
       m.client_id, m.sequence, m.body AS text,
       floor(extract(epoch FROM m.sent_at) * 1000)::bigint AS sent_at,
       CASE WHEN progress.last_read >= m.sequence THEN 'read'
            WHEN progress.delivered >= m.sequence THEN 'delivered'
            ELSE 'sent' END AS status,
       CASE WHEN media.id IS NULL THEN NULL ELSE
         jsonb_build_object('id',media.id,'width',media.width,'height',media.height)
       END AS media
FROM messages m
JOIN users u ON u.id = m.sender_id
LEFT JOIN media ON media.id=m.media_id
CROSS JOIN LATERAL (
    SELECT min(other.last_read) AS last_read, min(other.delivered) AS delivered
    FROM conversation_members other
    WHERE other.conversation_id = m.conversation_id AND other.user_id <> m.sender_id
) progress;

CREATE OR REPLACE VIEW messages_with_reactions AS
SELECT m.*, coalesce((
    SELECT jsonb_agg(jsonb_build_object('user_id', r.user_id, 'emoji', r.emoji)
                     ORDER BY r.user_id)
    FROM message_reactions r WHERE r.message_id=m.id
), '[]'::jsonb) AS reactions
FROM message_details m;
