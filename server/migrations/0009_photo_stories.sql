-- A photo story holds an uploaded picture, with its caption in `body`.
ALTER TABLE stories
    ADD COLUMN media_id uuid REFERENCES media(id) ON DELETE RESTRICT,
    DROP CONSTRAINT stories_kind_check,
    DROP CONSTRAINT stories_check,
    ADD CONSTRAINT stories_kind_check CHECK (kind IN ('picture','text','photo')),
    ADD CONSTRAINT stories_check CHECK (
        (kind='picture' AND picture_key IS NOT NULL AND media_id IS NULL AND body IS NULL AND tone IS NULL)
        OR (kind='text' AND picture_key IS NULL AND media_id IS NULL AND body IS NOT NULL
            AND char_length(body) BETWEEN 1 AND 1000 AND tone IS NOT NULL AND tone BETWEEN 1 AND 3)
        OR (kind='photo' AND picture_key IS NULL AND media_id IS NOT NULL AND tone IS NULL
            AND (body IS NULL OR char_length(body) BETWEEN 1 AND 200))
    );

CREATE OR REPLACE VIEW story_details AS
SELECT s.owner_id, u.display_name AS name, u.avatar_key, s.kind, s.picture_key,
       s.body AS text, s.tone,
       floor(extract(epoch FROM s.created_at)*1000)::bigint AS created_at,
       floor(extract(epoch FROM s.expires_at)*1000)::bigint AS expires_at,
       CASE WHEN media.id IS NULL THEN NULL ELSE
           jsonb_build_object('id',media.id,'width',media.width,'height',media.height)
       END AS media
FROM stories s
JOIN users u ON u.id=s.owner_id
LEFT JOIN media ON media.id=s.media_id
WHERE s.expires_at>now();
