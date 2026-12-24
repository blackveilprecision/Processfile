-- Version 1. State is stored as JSON; its own version is in `state_version`.

CREATE TABLE snapshots (
    id TEXT PRIMARY KEY,
    content TEXT NOT NULL,
    recorded_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ'))
) STRICT;

-- The files are in the directory `artifacts`. A row is added only after its file is complete.
CREATE TABLE artifacts (
    digest TEXT PRIMARY KEY,
    size INTEGER NOT NULL,
    recorded_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ'))
) STRICT;

-- The current state. It follows from the events, so nothing is lost by replacing it.
CREATE TABLE runs (
    id TEXT PRIMARY KEY,
    state_version INTEGER NOT NULL,
    sequence INTEGER NOT NULL,
    state TEXT NOT NULL
) STRICT;

CREATE TABLE events (
    run TEXT NOT NULL REFERENCES runs,
    sequence INTEGER NOT NULL,
    id TEXT NOT NULL UNIQUE,
    rules INTEGER NOT NULL,
    snapshot TEXT NOT NULL REFERENCES snapshots,
    body TEXT NOT NULL,
    artifact TEXT REFERENCES artifacts,
    recorded_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ')),
    PRIMARY KEY (run, sequence)
) STRICT;

CREATE TABLE decisions (
    run TEXT NOT NULL,
    sequence INTEGER NOT NULL,
    position INTEGER NOT NULL,
    kind TEXT NOT NULL,
    outcome TEXT NOT NULL,
    reason TEXT NOT NULL,
    evidence TEXT NOT NULL,
    PRIMARY KEY (run, sequence, position),
    FOREIGN KEY (run, sequence) REFERENCES events
) STRICT;

CREATE TRIGGER snapshots_keep BEFORE UPDATE ON snapshots BEGIN SELECT RAISE(ABORT, 'snapshots never change'); END;
CREATE TRIGGER snapshots_stay BEFORE DELETE ON snapshots BEGIN SELECT RAISE(ABORT, 'snapshots never change'); END;
CREATE TRIGGER artifacts_keep BEFORE UPDATE ON artifacts BEGIN SELECT RAISE(ABORT, 'artifacts never change'); END;
CREATE TRIGGER artifacts_stay BEFORE DELETE ON artifacts BEGIN SELECT RAISE(ABORT, 'artifacts never change'); END;
CREATE TRIGGER events_keep BEFORE UPDATE ON events BEGIN SELECT RAISE(ABORT, 'history never changes'); END;
CREATE TRIGGER events_stay BEFORE DELETE ON events BEGIN SELECT RAISE(ABORT, 'history never changes'); END;
CREATE TRIGGER decisions_keep BEFORE UPDATE ON decisions BEGIN SELECT RAISE(ABORT, 'history never changes'); END;
CREATE TRIGGER decisions_stay BEFORE DELETE ON decisions BEGIN SELECT RAISE(ABORT, 'history never changes'); END;
