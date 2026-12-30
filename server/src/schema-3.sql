-- A private account signs in with a username and a password instead of Discord.
-- Its `accounts.discord_id` is `private:` and its own ID, which can't be a
-- Discord ID, as those are only digits. The username is the name of the account;
-- here it is in lower case, so that no two differ only in that.
CREATE TABLE passwords (
    account      TEXT PRIMARY KEY REFERENCES accounts (id) ON DELETE CASCADE,
    username_key TEXT NOT NULL UNIQUE,
    hash         TEXT NOT NULL
) STRICT;

-- Links for setting a new password. Each account has at most one, and only a
-- hash of what is in the link is kept.
CREATE TABLE password_resets (
    code_hash  BLOB PRIMARY KEY,
    account    TEXT NOT NULL UNIQUE REFERENCES accounts (id) ON DELETE CASCADE,
    expires_at INTEGER NOT NULL
) STRICT;
