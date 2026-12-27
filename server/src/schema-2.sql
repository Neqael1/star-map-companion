-- Ranks are for members: an owner may do everything, and has the stored one
-- again after stepping down. The higher the position, the higher the rank. The
-- lowest is the default, which new players get and which always stays.
CREATE TABLE ranks (
    id          TEXT PRIMARY KEY,
    name        TEXT NOT NULL,
    permissions TEXT NOT NULL,
    position    INTEGER NOT NULL CHECK ((position = 0) = (id = 'member'))
) STRICT;
INSERT INTO ranks (id, name, permissions, position) VALUES
    ('officer', 'Officer', '["invite","remove_members","assign_ranks","view_log"]', 1),
    ('member', 'Member', '[]', 0);

-- Never null. SQLite can't add a column that says so and refers to a table.
ALTER TABLE accounts ADD COLUMN rank TEXT REFERENCES ranks (id);
UPDATE accounts SET rank = 'member';

-- Whether an owner removed them: then only an owner lets them back in.
ALTER TABLE blocked ADD COLUMN by_owner INTEGER NOT NULL DEFAULT 1;

-- When a session of a browser ends. One of an app has nothing here: it ends when
-- it isn't used any more.
ALTER TABLE sessions ADD COLUMN web_until INTEGER;

-- What was done, by and to whom. Only ever account IDs, and only of accounts
-- and removed players that are still stored. A number is never used twice, so
-- that reading on from one is reliable.
CREATE TABLE activity (
    id      INTEGER PRIMARY KEY AUTOINCREMENT,
    at      INTEGER NOT NULL,
    kind    TEXT NOT NULL,
    actor   TEXT,
    subject TEXT,
    detail  TEXT NOT NULL
) STRICT;
-- For the limit on how much one member may add. Joining doesn't count.
CREATE INDEX activity_by_actor ON activity (actor, at) WHERE kind <> 'joined';
