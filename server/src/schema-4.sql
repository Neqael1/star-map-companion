-- Whether others see that the player is online. That they are is only ever kept
-- in memory.
ALTER TABLE accounts ADD COLUMN visible INTEGER NOT NULL DEFAULT 1;

-- The day the player was last seen before the one in `last_seen_at`. As long as
-- that is today, this one is shown, or it would tell who has just connected.
ALTER TABLE accounts ADD COLUMN seen_before INTEGER NOT NULL DEFAULT 0;
UPDATE accounts SET seen_before = last_seen_at;
