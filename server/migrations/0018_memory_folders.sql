-- How each member has named and coloured a memory's folder.
ALTER TABLE memory_members ADD COLUMN label text CHECK (char_length(label) BETWEEN 1 AND 40);
ALTER TABLE memory_members ADD COLUMN colour smallint NOT NULL DEFAULT 0 CHECK (colour BETWEEN 0 AND 7);
