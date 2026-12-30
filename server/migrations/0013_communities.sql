-- A community has an admin, a description and a picture of its own.
ALTER TABLE conversations
    ADD COLUMN created_by uuid REFERENCES users(id) ON DELETE SET NULL,
    ADD COLUMN admin_id uuid REFERENCES users(id) ON DELETE SET NULL,
    ADD COLUMN about text NOT NULL DEFAULT '' CHECK (char_length(about) <= 200),
    ADD COLUMN photo_id uuid REFERENCES media(id) ON DELETE RESTRICT;

-- Someone who left keeps their row, because their messages hang from it.
ALTER TABLE conversation_members ADD COLUMN left_at timestamptz;

-- A line about the community itself, such as someone joining. `about_id` is whom it is about.
ALTER TABLE messages
    ADD COLUMN notice text CHECK (notice IN ('created','added','removed','left','admin','name','about','photo')),
    ADD COLUMN about_id uuid REFERENCES users(id) ON DELETE SET NULL;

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
       m.deleted_at IS NOT NULL AS deleted,
       m.notice, m.about_id, subject.display_name AS about_name
FROM messages m
JOIN users u ON u.id = m.sender_id
LEFT JOIN users subject ON subject.id=m.about_id
LEFT JOIN media ON media.id=m.media_id
LEFT JOIN messages quoted ON quoted.id=m.reply_to
LEFT JOIN users writer ON writer.id=quoted.sender_id
CROSS JOIN LATERAL (
    SELECT min(other.last_read) AS last_read, min(other.delivered) AS delivered
    FROM conversation_members other
    WHERE other.conversation_id = m.conversation_id AND other.user_id <> m.sender_id
      AND other.left_at IS NULL
) progress;

CREATE VIEW messages_with_reactions AS
SELECT m.*, coalesce((
    SELECT jsonb_agg(jsonb_build_object('user_id', r.user_id, 'emoji', r.emoji)
                     ORDER BY r.user_id)
    FROM message_reactions r WHERE r.message_id=m.id
), '[]'::jsonb) AS reactions
FROM message_details m;
