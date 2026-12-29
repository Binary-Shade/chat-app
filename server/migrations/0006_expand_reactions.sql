ALTER TABLE message_reactions
    DROP CONSTRAINT message_reactions_emoji_check,
    ADD CONSTRAINT message_reactions_emoji_check CHECK (
        emoji IN ('❤️', '😂', '🤣', '🔥', '👀', '😱', '🤔', '🤦', '😭', '👍', '😮', '😢', '🙏')
    );
