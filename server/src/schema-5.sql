-- Hauls that members post, divided into the parts that others claim. What was
-- posted never changes afterwards. `version` goes up with everything else that
-- does. `post_key` is the poster's own name for what they sent, so that sending
-- it again doesn't post it twice. `scu`, `origins` and `destinations` sum up the
-- stops, or listing hauls would mean reading all of them.
CREATE TABLE hauls (
    number              INTEGER PRIMARY KEY,
    id                  TEXT NOT NULL UNIQUE,
    version             INTEGER NOT NULL DEFAULT 1,
    post_key            TEXT,
    poster              TEXT REFERENCES accounts (id) ON DELETE SET NULL,
    posted_at           INTEGER NOT NULL,
    closed_at           INTEGER,
    outcome             TEXT CHECK (outcome IN ('delivered', 'cancelled')),
    title               TEXT NOT NULL,
    note                TEXT,
    contract            TEXT,
    contract_definition TEXT,
    scu                 INTEGER,
    origins             TEXT NOT NULL,
    destinations        TEXT NOT NULL,
    CHECK ((closed_at IS NULL) = (outcome IS NULL)),
    UNIQUE (poster, post_key)
) STRICT;
CREATE INDEX hauls_by_end ON hauls (closed_at, posted_at);

-- `claim` is new each time somebody takes the part, and only its holder is told.
-- The two columns on what is done have a 0 or a 1 for each stop. The stops
-- themselves come last, so that the rest can be read without them.
CREATE TABLE haul_parts (
    id              TEXT PRIMARY KEY,
    haul            INTEGER NOT NULL REFERENCES hauls (number) ON DELETE CASCADE,
    position        INTEGER NOT NULL,
    holder          TEXT REFERENCES accounts (id) ON DELETE SET NULL,
    claim           TEXT,
    pickups_done    TEXT NOT NULL,
    deliveries_done TEXT NOT NULL,
    stops           TEXT NOT NULL,
    UNIQUE (haul, position)
) STRICT;
CREATE INDEX haul_parts_by_holder ON haul_parts (holder);
-- All that a list of hauls says about their parts.
CREATE INDEX haul_parts_at_a_glance
    ON haul_parts (haul, holder, pickups_done, deliveries_done);

-- Goes up with every change to any haul, so that apps know when to look again.
-- One row, which outlasts the hauls: the number must never go back. `epoch` is
-- new after each restore of a backup, so that apps know to send again what they
-- have told the server since.
CREATE TABLE haul_revision (
    one      INTEGER PRIMARY KEY CHECK (one = 1),
    revision INTEGER NOT NULL,
    epoch    TEXT NOT NULL
) STRICT;
INSERT INTO haul_revision (one, revision, epoch) VALUES (1, 1, lower(hex(randomblob(16))));

-- Officers look after hauls too, whatever that rank is called by now.
UPDATE ranks SET permissions = json_insert(permissions, '$[#]', 'manage_hauls')
WHERE id = 'officer';
