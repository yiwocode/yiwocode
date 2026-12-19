CREATE TABLE audit_queries (
    event_id BLOB PRIMARY KEY NOT NULL CHECK (length(event_id) = 16),
    recorded_at INTEGER NOT NULL CHECK (recorded_at >= 0),
    server_id TEXT NOT NULL,
    user_id TEXT NOT NULL,
    device_id BLOB NOT NULL CHECK (length(device_id) = 16),
    client TEXT NOT NULL CHECK (client IN ('web','cli')),
    action TEXT NOT NULL CHECK (action = 'audit.query'),
    request_id BLOB NOT NULL CHECK (length(request_id) = 16),
    outcome TEXT NOT NULL CHECK (outcome IN ('success','denied')),
    reason TEXT NOT NULL CHECK ((outcome = 'success' AND reason = 'listed')
                            OR (outcome = 'denied' AND reason = 'forbidden'))
) STRICT;

CREATE INDEX bootstrap_audit_page ON bootstrap_audit(unixepoch(recorded_at), unhex(event_id));

CREATE TRIGGER bootstrap_audit_no_update BEFORE UPDATE ON bootstrap_audit
BEGIN SELECT RAISE(ABORT, 'immutable audit record'); END;

CREATE TRIGGER bootstrap_audit_no_delete BEFORE DELETE ON bootstrap_audit
BEGIN SELECT RAISE(ABORT, 'immutable audit record'); END;

CREATE TRIGGER bootstrap_audit_no_replace BEFORE INSERT ON bootstrap_audit
WHEN EXISTS (SELECT 1 FROM bootstrap_audit WHERE event_id = NEW.event_id OR rowid = NEW.rowid)
  OR (NEW.result = 'created' AND EXISTS (SELECT 1 FROM bootstrap_audit WHERE result = 'created'))
BEGIN SELECT RAISE(ABORT, 'immutable audit record'); END;

CREATE INDEX password_audit_page ON password_audit(recorded_at, event_id);

CREATE TRIGGER password_audit_no_update BEFORE UPDATE ON password_audit
BEGIN SELECT RAISE(ABORT, 'immutable audit record'); END;

CREATE TRIGGER password_audit_no_delete BEFORE DELETE ON password_audit
BEGIN SELECT RAISE(ABORT, 'immutable audit record'); END;

CREATE TRIGGER password_audit_no_replace BEFORE INSERT ON password_audit
WHEN EXISTS (SELECT 1 FROM password_audit WHERE event_id = NEW.event_id OR rowid = NEW.rowid)
BEGIN SELECT RAISE(ABORT, 'immutable audit record'); END;

CREATE INDEX step_up_audit_page ON step_up_audit(recorded_at, event_id);

CREATE TRIGGER step_up_audit_no_update BEFORE UPDATE ON step_up_audit
BEGIN SELECT RAISE(ABORT, 'immutable audit record'); END;

CREATE TRIGGER step_up_audit_no_delete BEFORE DELETE ON step_up_audit
BEGIN SELECT RAISE(ABORT, 'immutable audit record'); END;

CREATE TRIGGER step_up_audit_no_replace BEFORE INSERT ON step_up_audit
WHEN EXISTS (SELECT 1 FROM step_up_audit WHERE event_id = NEW.event_id OR rowid = NEW.rowid)
BEGIN SELECT RAISE(ABORT, 'immutable audit record'); END;

CREATE INDEX mfa_audit_page ON mfa_audit(recorded_at, event_id);

CREATE TRIGGER mfa_audit_no_update BEFORE UPDATE ON mfa_audit
BEGIN SELECT RAISE(ABORT, 'immutable audit record'); END;

CREATE TRIGGER mfa_audit_no_delete BEFORE DELETE ON mfa_audit
BEGIN SELECT RAISE(ABORT, 'immutable audit record'); END;

CREATE TRIGGER mfa_audit_no_replace BEFORE INSERT ON mfa_audit
WHEN EXISTS (SELECT 1 FROM mfa_audit WHERE event_id = NEW.event_id OR rowid = NEW.rowid)
BEGIN SELECT RAISE(ABORT, 'immutable audit record'); END;

CREATE INDEX device_audit_page ON device_audit(recorded_at, event_id);

CREATE TRIGGER device_audit_no_update BEFORE UPDATE ON device_audit
BEGIN SELECT RAISE(ABORT, 'immutable audit record'); END;

CREATE TRIGGER device_audit_no_delete BEFORE DELETE ON device_audit
BEGIN SELECT RAISE(ABORT, 'immutable audit record'); END;

CREATE TRIGGER device_audit_no_replace BEFORE INSERT ON device_audit
WHEN EXISTS (SELECT 1 FROM device_audit WHERE event_id = NEW.event_id OR rowid = NEW.rowid)
BEGIN SELECT RAISE(ABORT, 'immutable audit record'); END;

CREATE INDEX device_management_audit_page ON device_management_audit(recorded_at, event_id);

CREATE TRIGGER device_management_audit_no_update BEFORE UPDATE ON device_management_audit
BEGIN SELECT RAISE(ABORT, 'immutable audit record'); END;

CREATE TRIGGER device_management_audit_no_delete BEFORE DELETE ON device_management_audit
BEGIN SELECT RAISE(ABORT, 'immutable audit record'); END;

CREATE TRIGGER device_management_audit_no_replace BEFORE INSERT ON device_management_audit
WHEN EXISTS (SELECT 1 FROM device_management_audit WHERE event_id = NEW.event_id OR rowid = NEW.rowid)
BEGIN SELECT RAISE(ABORT, 'immutable audit record'); END;

CREATE INDEX audit_queries_page ON audit_queries(recorded_at, event_id);

CREATE TRIGGER audit_queries_no_update BEFORE UPDATE ON audit_queries
BEGIN SELECT RAISE(ABORT, 'immutable audit record'); END;

CREATE TRIGGER audit_queries_no_delete BEFORE DELETE ON audit_queries
BEGIN SELECT RAISE(ABORT, 'immutable audit record'); END;

CREATE TRIGGER audit_queries_no_replace BEFORE INSERT ON audit_queries
WHEN EXISTS (SELECT 1 FROM audit_queries WHERE event_id = NEW.event_id OR rowid = NEW.rowid)
BEGIN SELECT RAISE(ABORT, 'immutable audit record'); END;
