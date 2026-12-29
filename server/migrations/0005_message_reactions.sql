CREATE TABLE message_reactions (
    message_id uuid NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    user_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    emoji text NOT NULL CHECK (emoji IN ('👍', '❤️', '😂', '😮', '😢', '🙏')),
    PRIMARY KEY (message_id, user_id)
);

CREATE VIEW messages_with_reactions AS
SELECT m.*, coalesce((
    SELECT jsonb_agg(jsonb_build_object('user_id', r.user_id, 'emoji', r.emoji)
                     ORDER BY r.user_id)
    FROM message_reactions r
    WHERE r.message_id = m.id
), '[]'::jsonb) AS reactions
FROM message_details m;
