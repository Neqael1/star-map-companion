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
-- hash of what is in the link is kept. `made_by` is the owner who made it, or
-- nothing for whoever runs the server. It ends when that owner is one no more.
CREATE TABLE password_resets (
    code_hash  BLOB PRIMARY KEY,
    account    TEXT NOT NULL UNIQUE REFERENCES accounts (id) ON DELETE CASCADE,
    made_by    TEXT REFERENCES accounts (id) ON DELETE CASCADE,
    expires_at INTEGER NOT NULL
) STRICT;
CREATE INDEX password_resets_by_maker ON password_resets (made_by);

-- Browsers in which somebody used the right password. They have tries of their
-- own, so that others who guess at it can't keep the player out. A cookie holds
-- the secret; it is worth nothing without the password.
CREATE TABLE known_browsers (
    secret_hash BLOB PRIMARY KEY,
    account     TEXT NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    ends_at     INTEGER NOT NULL
) STRICT;
CREATE INDEX known_browsers_by_account ON known_browsers (account);
