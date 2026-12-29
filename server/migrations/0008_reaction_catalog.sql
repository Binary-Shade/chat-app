-- The accepted reactions come from `reactions/`, so the table only bounds the length.
ALTER TABLE message_reactions
    DROP CONSTRAINT message_reactions_emoji_check,
    ADD CONSTRAINT message_reactions_emoji_check CHECK (char_length(emoji) BETWEEN 1 AND 32);
