-- Which feedback reports were passed on, so that none is passed on twice and
-- nobody sends too many. Nothing of what is in them. `issue_at` is when the
-- server last tried to open the issue, which may have worked although no answer
-- came. `state` is `open` until the issue is there, or `empty` if it was found
-- later that nothing had arrived. A deleted account takes its rows with it,
-- except for those still `open`: they stay without it until they are done.
CREATE TABLE feedback_reports (
    id       TEXT PRIMARY KEY,
    account  TEXT REFERENCES accounts (id) ON DELETE SET NULL,
    sent_at  INTEGER NOT NULL,
    tried_at INTEGER NOT NULL,
    issue_at INTEGER,
    state    TEXT NOT NULL DEFAULT 'open' CHECK (state IN ('open', 'done', 'empty'))
) STRICT;
CREATE INDEX feedback_reports_by_account ON feedback_reports (account, sent_at);

-- When the reports of the last day came, whoever they were from. This is apart
-- from them, or deleting an account would make room for more.
CREATE TABLE feedback_times (
    sent_at INTEGER NOT NULL
) STRICT;
