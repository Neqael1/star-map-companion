-- Operations: events planned for a time, with roles that members sign up as.
-- `version` goes up when what an operation is changes, `changes` also with the
-- sign-ups. `post_key` is the creator's own name for what they sent, so that
-- sending it again doesn't create it twice. `gone_roles` are the IDs of roles
-- that an edit has taken away, to tell them from ones that never were. The
-- description comes last, so that the rest can be read without it.
CREATE TABLE operations (
    number       INTEGER PRIMARY KEY,
    id           TEXT NOT NULL UNIQUE,
    version      INTEGER NOT NULL DEFAULT 1,
    changes      INTEGER NOT NULL DEFAULT 1,
    post_key     TEXT,
    creator      TEXT REFERENCES accounts (id) ON DELETE SET NULL,
    title        TEXT NOT NULL,
    place        TEXT,
    starts_at    INTEGER NOT NULL,
    minutes      INTEGER NOT NULL,
    ends_at      INTEGER NOT NULL,
    cancelled_at INTEGER,
    gone_roles   TEXT NOT NULL DEFAULT '[]',
    description  TEXT,
    UNIQUE (creator, post_key)
) STRICT;
CREATE INDEX operations_by_end ON operations (ends_at);

CREATE TABLE operation_roles (
    id        TEXT PRIMARY KEY,
    operation INTEGER NOT NULL REFERENCES operations (number) ON DELETE CASCADE,
    position  INTEGER NOT NULL,
    name      TEXT NOT NULL,
    places    INTEGER
) STRICT;
CREATE INDEX operation_roles_of ON operation_roles (operation, position);

-- One answer for each member. `role` is only there for who is going, and empty
-- again if the role is taken away. Who has a place and who is on reserve is
-- not stored: it follows from `joined`, which is the operation's `changes` at
-- the time they joined the role, or gave that answer. `signed_for` is the start
-- they answered for.
CREATE TABLE operation_signups (
    operation  INTEGER NOT NULL REFERENCES operations (number) ON DELETE CASCADE,
    account    TEXT NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    answer     TEXT NOT NULL CHECK (answer IN ('going', 'maybe', 'no')),
    role       TEXT REFERENCES operation_roles (id) ON DELETE SET NULL,
    ship       TEXT,
    signed_for INTEGER NOT NULL,
    joined     INTEGER NOT NULL,
    PRIMARY KEY (operation, account)
) STRICT, WITHOUT ROWID;
CREATE INDEX operation_signups_by_account ON operation_signups (account);
CREATE INDEX operation_signups_by_role ON operation_signups (role);
-- All that a list of operations counts.
CREATE INDEX operation_signups_at_a_glance
    ON operation_signups (operation, answer, role, joined);

-- Like haul_revision, for operations.
CREATE TABLE operation_revision (
    one      INTEGER PRIMARY KEY CHECK (one = 1),
    revision INTEGER NOT NULL,
    epoch    TEXT NOT NULL
) STRICT;
INSERT INTO operation_revision (one, revision, epoch) VALUES (1, 1, lower(hex(randomblob(16))));

-- So do ranks above Officer that could give it until now: they give ranks and
-- allow all that it did. Or they no longer could. Before Officer itself is changed.
UPDATE ranks SET permissions = json_insert(permissions, '$[#]', 'manage_operations')
WHERE position > (SELECT position FROM ranks WHERE id = 'officer')
    AND EXISTS (SELECT 1 FROM json_each(ranks.permissions) WHERE value = 'assign_ranks')
    AND NOT EXISTS (
        SELECT 1 FROM json_each((SELECT permissions FROM ranks WHERE id = 'officer'))
        WHERE value NOT IN (SELECT value FROM json_each(ranks.permissions)));

-- Officers plan operations, whatever that rank is called by now.
UPDATE ranks SET permissions = json_insert(permissions, '$[#]', 'manage_operations')
WHERE id = 'officer';
