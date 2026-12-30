-- The admin can close a community before its end date.
ALTER TABLE messages DROP CONSTRAINT messages_notice_check;
ALTER TABLE messages ADD CONSTRAINT messages_notice_check CHECK
    (notice IN ('created','added','removed','left','admin','name','about','photo','joined','ends','closed'));

-- The photo wall lists only the messages that have one.
CREATE INDEX messages_by_photo ON messages(conversation_id, sequence) WHERE media_id IS NOT NULL;
