CREATE TABLE IF NOT EXISTS pastes (
    id                TEXT PRIMARY KEY CHECK (char_length(id) = 10),
    title             TEXT NOT NULL DEFAULT '',
    language          TEXT NOT NULL DEFAULT 'text',
    content           TEXT NOT NULL,
    size_bytes        INTEGER NOT NULL CHECK (size_bytes >= 0),
    visibility        TEXT NOT NULL DEFAULT 'unlisted' CHECK (visibility IN ('public', 'unlisted')),
    burn_after_read   BOOLEAN NOT NULL DEFAULT false,
    password_hash     TEXT,
    delete_token_hash BYTEA NOT NULL,
    views             BIGINT NOT NULL DEFAULT 0,
    created_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at        TIMESTAMPTZ,
    burned_at         TIMESTAMPTZ
);

CREATE INDEX IF NOT EXISTS pastes_expires_at_idx ON pastes (expires_at) WHERE expires_at IS NOT NULL;
CREATE INDEX IF NOT EXISTS pastes_burned_at_idx ON pastes (burned_at) WHERE burned_at IS NOT NULL;
CREATE INDEX IF NOT EXISTS pastes_public_recent_idx ON pastes (created_at DESC) WHERE visibility = 'public';
