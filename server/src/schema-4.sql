-- Whether others see that the player is online. That they are is only ever kept
-- in memory.
ALTER TABLE accounts ADD COLUMN visible INTEGER NOT NULL DEFAULT 1;
