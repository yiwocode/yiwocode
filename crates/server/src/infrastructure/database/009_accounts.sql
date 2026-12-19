CREATE TABLE account_audit (
    event_id BLOB PRIMARY KEY NOT NULL CHECK (length(event_id) = 16),
    recorded_at INTEGER NOT NULL CHECK (recorded_at >= 0),
    server_id TEXT NOT NULL,
    user_id TEXT NOT NULL,
    device_id BLOB NOT NULL CHECK (length(device_id) = 16),
    client TEXT NOT NULL CHECK (client IN ('web','cli')),
    action TEXT NOT NULL CHECK (action IN ('account.create','account.reissue','account.role','account.disable')),
    request_id BLOB NOT NULL CHECK (length(request_id) = 16),
    target_id TEXT,
    outcome TEXT NOT NULL CHECK (outcome IN ('success','denied')),
    reason TEXT NOT NULL CHECK ((outcome = 'denied' AND reason = 'denied') OR
        (outcome = 'success' AND target_id IS NOT NULL AND (
            (action IN ('account.create','account.role') AND reason IN ('admin','member','viewer')) OR
            (action = 'account.reissue' AND reason = 'issued') OR
            (action = 'account.disable' AND reason = 'disabled'))))
) STRICT;

CREATE INDEX account_audit_page ON account_audit(recorded_at, event_id);

CREATE TRIGGER account_audit_no_update BEFORE UPDATE ON account_audit
BEGIN SELECT RAISE(ABORT, 'immutable audit record'); END;

CREATE TRIGGER account_audit_no_delete BEFORE DELETE ON account_audit
BEGIN SELECT RAISE(ABORT, 'immutable audit record'); END;

CREATE TRIGGER account_audit_no_replace BEFORE INSERT ON account_audit
WHEN EXISTS (SELECT 1 FROM account_audit WHERE event_id = NEW.event_id OR rowid = NEW.rowid)
BEGIN SELECT RAISE(ABORT, 'immutable audit record'); END;
