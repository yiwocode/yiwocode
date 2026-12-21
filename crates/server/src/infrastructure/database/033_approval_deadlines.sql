CREATE TABLE approval_deadlines (
    command_id TEXT PRIMARY KEY NOT NULL REFERENCES dispatch_attempts(command_id),
    issued_at INTEGER NOT NULL CHECK(issued_at>=0),
    expires_at INTEGER NOT NULL CHECK(expires_at>issued_at AND expires_at-issued_at<=604800)
) STRICT;

CREATE TRIGGER approval_deadline_no_replace BEFORE INSERT ON approval_deadlines
WHEN EXISTS(SELECT 1 FROM approval_deadlines WHERE command_id=NEW.command_id OR rowid=NEW.rowid)
    OR NOT EXISTS(SELECT 1 FROM interaction_requests WHERE command_id=NEW.command_id AND kind='approval' AND state='pending')
BEGIN SELECT RAISE(ABORT, 'invalid approval deadline'); END;

CREATE TRIGGER approval_deadline_no_update BEFORE UPDATE ON approval_deadlines
BEGIN SELECT RAISE(ABORT, 'immutable approval deadline'); END;

CREATE TRIGGER approval_deadline_no_delete BEFORE DELETE ON approval_deadlines
BEGIN SELECT RAISE(ABORT, 'immutable approval deadline'); END;
