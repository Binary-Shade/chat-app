-- A community can end, and be joined with a code or by tapping the admin's phone.
ALTER TABLE conversations
    ADD COLUMN ends_at timestamptz,
    ADD COLUMN invite_code text UNIQUE;

-- Someone the admin removed cannot let themselves back in with the code.
ALTER TABLE conversation_members ADD COLUMN removed boolean NOT NULL DEFAULT false;

ALTER TABLE messages DROP CONSTRAINT messages_notice_check;
ALTER TABLE messages ADD CONSTRAINT messages_notice_check CHECK
    (notice IN ('created','added','removed','left','admin','name','about','photo','joined','ends'));

-- A request with a community is an invitation into it, from its admin.
ALTER TABLE connect_requests ADD COLUMN circle_id uuid REFERENCES conversations(id) ON DELETE CASCADE;
