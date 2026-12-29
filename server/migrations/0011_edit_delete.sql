-- A sender may change or delete a message. A deleted one keeps its place and loses its content.
ALTER TABLE messages
    ADD COLUMN edited_at timestamptz,
    ADD COLUMN deleted_at timestamptz,
    DROP CONSTRAINT message_text_or_media,
    ADD CONSTRAINT message_text_or_media CHECK (
        (deleted_at IS NOT NULL AND body = '' AND media_id IS NULL)
        OR (deleted_at IS NULL AND media_id IS NULL AND char_length(body) BETWEEN 1 AND 4000)
        OR (deleted_at IS NULL AND media_id IS NOT NULL AND char_length(body) BETWEEN 0 AND 4000)
    );

-- Clearing and deleting a chat affect one member: history up to `cleared` is not theirs to see,
-- and the chat is off their list until a message follows `hidden_at`.
ALTER TABLE conversation_members
    ADD COLUMN cleared bigint NOT NULL DEFAULT 0,
    ADD COLUMN hidden_at bigint;

-- The views list their columns when made, so both are made again.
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
       END AS media,
       CASE WHEN quoted.id IS NULL THEN NULL ELSE
         jsonb_build_object('id',quoted.id,'sender_id',quoted.sender_id,
           'sender_name',writer.display_name,'text',left(quoted.body,200),
           'photo',quoted.media_id IS NOT NULL,'deleted',quoted.deleted_at IS NOT NULL)
       END AS reply_to,
       m.edited_at IS NOT NULL AS edited,
       m.deleted_at IS NOT NULL AS deleted
FROM messages m
JOIN users u ON u.id = m.sender_id
LEFT JOIN media ON media.id=m.media_id
LEFT JOIN messages quoted ON quoted.id=m.reply_to
LEFT JOIN users writer ON writer.id=quoted.sender_id
CROSS JOIN LATERAL (
    SELECT min(other.last_read) AS last_read, min(other.delivered) AS delivered
    FROM conversation_members other
    WHERE other.conversation_id = m.conversation_id AND other.user_id <> m.sender_id
) progress;

CREATE VIEW messages_with_reactions AS
SELECT m.*, coalesce((
    SELECT jsonb_agg(jsonb_build_object('user_id', r.user_id, 'emoji', r.emoji)
                     ORDER BY r.user_id)
    FROM message_reactions r WHERE r.message_id=m.id
), '[]'::jsonb) AS reactions
FROM message_details m;
