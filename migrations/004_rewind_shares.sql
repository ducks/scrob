-- One opt-in snapshot per account/year. Revocation deletes the bearer token;
-- enabling again creates a fresh URL. Profile privacy is independent.
CREATE TABLE rewind_shares (
    user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    year INTEGER NOT NULL CHECK (year BETWEEN 1 AND 9999),
    token TEXT NOT NULL UNIQUE,
    snapshot JSONB NOT NULL,
    updated_at BIGINT NOT NULL,
    PRIMARY KEY (user_id, year)
);
