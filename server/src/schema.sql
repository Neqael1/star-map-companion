-- Times are Unix milliseconds. Those of last use only name the day.
CREATE TABLE accounts (
    id           TEXT PRIMARY KEY,
    discord_id   TEXT NOT NULL UNIQUE,
    name         TEXT NOT NULL,
    role         TEXT NOT NULL CHECK (role IN ('owner', 'member')),
    joined_at    INTEGER NOT NULL,
    last_seen_at INTEGER NOT NULL
) STRICT;

CREATE TABLE sessions (
    token_hash   BLOB PRIMARY KEY,
    account      TEXT NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    device       TEXT NOT NULL,
    last_used_at INTEGER NOT NULL
) STRICT;
CREATE INDEX sessions_by_account ON sessions (account);

-- An invite that is used up is deleted. Those for an owner come from the
-- server itself and have no creator.
CREATE TABLE invites (
    id         TEXT PRIMARY KEY,
    code       TEXT NOT NULL UNIQUE,
    role       TEXT NOT NULL CHECK (role IN ('owner', 'member')),
    uses_left  INTEGER NOT NULL CHECK (uses_left > 0),
    expires_at INTEGER NOT NULL,
    created_by TEXT REFERENCES accounts (id) ON DELETE CASCADE
) STRICT;
CREATE INDEX invites_by_creator ON invites (created_by);

-- Removed players. The ID is the one their account had, which the owner lifts
-- the block by, so that the Discord ID never leaves the server. `blocked_at`
-- only names the day.
CREATE TABLE blocked (
    discord_id TEXT PRIMARY KEY,
    id         TEXT NOT NULL UNIQUE,
    name       TEXT NOT NULL,
    blocked_at INTEGER NOT NULL
) STRICT;
