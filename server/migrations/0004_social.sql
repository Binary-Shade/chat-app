CREATE TABLE contacts (
    owner_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 40),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (owner_id, user_id),
    CHECK (owner_id <> user_id)
);
CREATE INDEX contacts_by_user ON contacts(user_id, owner_id);

CREATE TABLE stories (
    owner_id uuid PRIMARY KEY REFERENCES users ON DELETE CASCADE,
    kind text NOT NULL CHECK (kind IN ('picture','text')),
    picture_key text,
    body text,
    tone integer,
    created_at timestamptz NOT NULL DEFAULT now(),
    expires_at timestamptz NOT NULL DEFAULT now() + interval '24 hours',
    CHECK (
        (kind='picture' AND picture_key IS NOT NULL AND body IS NULL AND tone IS NULL)
        OR (kind='text' AND picture_key IS NULL AND body IS NOT NULL
            AND char_length(body) BETWEEN 1 AND 1000 AND tone IS NOT NULL AND tone BETWEEN 1 AND 3)
    )
);
CREATE INDEX stories_expiry ON stories(expires_at);

CREATE VIEW story_details AS
SELECT s.owner_id, u.display_name AS name, u.avatar_key, s.kind, s.picture_key,
       s.body AS text, s.tone,
       floor(extract(epoch FROM s.created_at)*1000)::bigint AS created_at,
       floor(extract(epoch FROM s.expires_at)*1000)::bigint AS expires_at
FROM stories s JOIN users u ON u.id=s.owner_id
WHERE s.expires_at>now();

CREATE TABLE connect_requests (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    sender_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    receiver_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    expires_at timestamptz NOT NULL DEFAULT now()+interval '60 seconds',
    CHECK (sender_id<>receiver_id)
);
CREATE UNIQUE INDEX one_request_per_pair ON connect_requests
    (least(sender_id,receiver_id), greatest(sender_id,receiver_id));
CREATE INDEX requests_expiry ON connect_requests(expires_at);
