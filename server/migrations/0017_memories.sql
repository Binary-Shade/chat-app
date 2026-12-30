-- What each member keeps of an ended community after the community itself is deleted.
CREATE TABLE memories (
    -- The community's own ID. No foreign key: the memory outlives it.
    id uuid PRIMARY KEY,
    title text NOT NULL,
    photo_id uuid REFERENCES media(id) ON DELETE SET NULL,
    started_at timestamptz NOT NULL,
    ended_at timestamptz NOT NULL,
    messages bigint NOT NULL
);

CREATE TABLE memory_members (
    memory_id uuid NOT NULL REFERENCES memories(id) ON DELETE CASCADE,
    user_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    -- The sequence up to which this member had cleared the chat.
    cleared bigint NOT NULL,
    -- Removed from this member's shelf.
    hidden boolean NOT NULL DEFAULT false,
    PRIMARY KEY (memory_id, user_id)
);
CREATE INDEX memory_members_by_user ON memory_members(user_id);

-- Every photo is remembered for the numbers. Only a few keep the picture itself.
CREATE TABLE memory_photos (
    memory_id uuid NOT NULL REFERENCES memories(id) ON DELETE CASCADE,
    message_id uuid NOT NULL,
    sender_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    sent_at timestamptz NOT NULL,
    sequence bigint NOT NULL,
    media_id uuid REFERENCES media(id) ON DELETE SET NULL,
    PRIMARY KEY (memory_id, message_id)
);
CREATE INDEX memory_photos_by_media ON memory_photos(media_id) WHERE media_id IS NOT NULL;
