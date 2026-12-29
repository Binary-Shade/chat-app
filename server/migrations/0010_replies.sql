-- A message may answer another one in the same chat.
ALTER TABLE messages ADD COLUMN reply_to uuid REFERENCES messages(id) ON DELETE SET NULL;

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
           'photo',quoted.media_id IS NOT NULL)
       END AS reply_to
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
