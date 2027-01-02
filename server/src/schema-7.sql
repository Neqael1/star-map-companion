-- Crews: whoever holds a part may offer seats, and others take them. What is
-- here about a claim is forgotten with it.
ALTER TABLE haul_parts ADD COLUMN seats INTEGER NOT NULL DEFAULT 0;

-- One row for each part and account. `removed` is 1 for who the holder has
-- removed: they are no longer in the crew and can't take a seat again.
CREATE TABLE haul_crew (
    part      TEXT NOT NULL REFERENCES haul_parts (id) ON DELETE CASCADE,
    account   TEXT NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    role      TEXT NOT NULL,
    joined_at INTEGER NOT NULL,
    removed   INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (part, account)
) STRICT;
CREATE INDEX haul_crew_by_account ON haul_crew (account);
-- Only who is in a crew, which is all that a list of hauls counts.
CREATE INDEX haul_crew_present ON haul_crew (part) WHERE NOT removed;

-- A list of hauls says how many seats are open. Without `seats` here it would
-- be read from behind the stops, which is what the index is there to avoid.
DROP INDEX haul_parts_at_a_glance;
CREATE INDEX haul_parts_at_a_glance
    ON haul_parts (haul, holder, pickups_done, deliveries_done, seats, id);

-- The parts that anybody may still claim, and nothing else. A list of them costs
-- no more however many others there are.
CREATE INDEX haul_parts_free ON haul_parts (haul, position)
    WHERE holder IS NULL AND instr(pickups_done || deliveries_done, '0') > 0;
