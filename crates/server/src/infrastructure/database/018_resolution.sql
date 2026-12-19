CREATE TABLE dispatch_resolutions (
    command_id TEXT PRIMARY KEY NOT NULL REFERENCES commands(command_id),
    attempt_id TEXT NOT NULL UNIQUE REFERENCES dispatch_attempts(attempt_id),
    decision TEXT NOT NULL CHECK(decision='closeWithoutRetry'),
    risk_confirmed INTEGER NOT NULL CHECK(risk_confirmed=1),
    previous_seq INTEGER NOT NULL CHECK(previous_seq>0)
) STRICT;

CREATE TRIGGER resolution_no_update BEFORE UPDATE ON dispatch_resolutions
BEGIN SELECT RAISE(ABORT, 'immutable resolution'); END;

CREATE TRIGGER resolution_no_delete BEFORE DELETE ON dispatch_resolutions
BEGIN SELECT RAISE(ABORT, 'immutable resolution'); END;

CREATE TRIGGER resolution_no_replace BEFORE INSERT ON dispatch_resolutions
WHEN EXISTS (SELECT 1 FROM dispatch_resolutions WHERE rowid=NEW.rowid OR command_id=NEW.command_id OR attempt_id=NEW.attempt_id)
BEGIN SELECT RAISE(ABORT, 'immutable resolution'); END;
