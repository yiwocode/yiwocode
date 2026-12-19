CREATE TABLE recovery_audit (
    event_id BLOB PRIMARY KEY NOT NULL CHECK (length(event_id) = 16),
    recorded_at INTEGER NOT NULL CHECK (recorded_at >= 0),
    server_id TEXT NOT NULL,
    user_id TEXT,
    action TEXT NOT NULL CHECK (action = 'admin.recover'),
    request_id BLOB NOT NULL CHECK (length(request_id) = 16),
    outcome TEXT NOT NULL CHECK (outcome IN ('success','denied')),
    reason TEXT NOT NULL CHECK ((outcome = 'success' AND reason = 'recovered' AND user_id IS NOT NULL)
                            OR (outcome = 'denied' AND reason = 'denied'))
) STRICT;

CREATE INDEX recovery_audit_page ON recovery_audit(recorded_at, event_id);

CREATE TRIGGER recovery_audit_no_update BEFORE UPDATE ON recovery_audit
BEGIN SELECT RAISE(ABORT, 'immutable audit record'); END;

CREATE TRIGGER recovery_audit_no_delete BEFORE DELETE ON recovery_audit
BEGIN SELECT RAISE(ABORT, 'immutable audit record'); END;

CREATE TRIGGER recovery_audit_no_replace BEFORE INSERT ON recovery_audit
WHEN EXISTS (SELECT 1 FROM recovery_audit WHERE event_id = NEW.event_id OR rowid = NEW.rowid)
BEGIN SELECT RAISE(ABORT, 'immutable audit record'); END;
