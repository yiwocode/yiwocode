ALTER TABLE recent_auth RENAME TO prior_proofs;
ALTER TABLE step_up_audit RENAME TO prior_step_up;

CREATE TABLE recent_auth (
    digest BLOB PRIMARY KEY NOT NULL CHECK (length(digest) = 32),
    server_id TEXT NOT NULL,
    user_id TEXT NOT NULL REFERENCES users(user_id),
    credential_version INTEGER NOT NULL CHECK (credential_version > 0),
    login_id BLOB NOT NULL CHECK (length(login_id) = 16),
    device_id BLOB NOT NULL CHECK (length(device_id) = 16),
    client TEXT NOT NULL CHECK (client IN ('web', 'cli')),
    purpose TEXT NOT NULL CHECK (purpose IN ('password', 'mfaEnroll', 'settings')),
    issued_at INTEGER NOT NULL CHECK (issued_at >= 0),
    expires_at INTEGER NOT NULL CHECK (expires_at > issued_at AND expires_at <= issued_at + 300)
) STRICT;

CREATE TABLE step_up_audit (
    event_id BLOB PRIMARY KEY NOT NULL CHECK (length(event_id) = 16),
    recorded_at INTEGER NOT NULL CHECK (recorded_at >= 0),
    server_id TEXT NOT NULL,
    user_id TEXT,
    device_id BLOB NOT NULL CHECK (length(device_id) = 16),
    client TEXT NOT NULL CHECK (client IN ('web', 'cli')),
    action TEXT NOT NULL CHECK (action IN ('password.reauth', 'mfaEnroll.reauth', 'password.change', 'settings.reauth', 'settings.change')),
    request_id BLOB NOT NULL CHECK (length(request_id) = 16),
    outcome TEXT NOT NULL CHECK (outcome IN ('success', 'denied')),
    reason TEXT NOT NULL
) STRICT;

INSERT INTO recent_auth SELECT * FROM prior_proofs;
INSERT INTO step_up_audit SELECT * FROM prior_step_up;
DROP TABLE prior_proofs;
DROP TABLE prior_step_up;

CREATE INDEX proof_user ON recent_auth(user_id);

CREATE INDEX proof_expiry ON recent_auth(expires_at);

CREATE INDEX step_up_audit_page ON step_up_audit(recorded_at, event_id);

CREATE TRIGGER step_up_audit_no_update BEFORE UPDATE ON step_up_audit
BEGIN SELECT RAISE(ABORT, 'immutable audit record'); END;

CREATE TRIGGER step_up_audit_no_delete BEFORE DELETE ON step_up_audit
BEGIN SELECT RAISE(ABORT, 'immutable audit record'); END;

CREATE TRIGGER step_up_audit_no_replace BEFORE INSERT ON step_up_audit
WHEN EXISTS (SELECT 1 FROM step_up_audit WHERE event_id = NEW.event_id OR rowid = NEW.rowid)
BEGIN SELECT RAISE(ABORT, 'immutable audit record'); END;

CREATE TABLE settings_revisions (
    revision INTEGER PRIMARY KEY CHECK(revision BETWEEN 2 AND 9007199254740991),
    user_id TEXT NOT NULL REFERENCES users(user_id),
    device_id BLOB NOT NULL CHECK(length(device_id)=16),
    login_id BLOB NOT NULL CHECK(length(login_id)=16),
    key_digest BLOB NOT NULL CHECK(length(key_digest)=32),
    request_digest BLOB NOT NULL CHECK(length(request_digest)=32),
    overrides TEXT NOT NULL CHECK(length(overrides)<=1024),
    recorded_at INTEGER NOT NULL CHECK(recorded_at>=0),
    UNIQUE(user_id,key_digest)
) STRICT;

CREATE TRIGGER settings_no_update BEFORE UPDATE ON settings_revisions
BEGIN SELECT RAISE(ABORT, 'immutable settings revision'); END;

CREATE TRIGGER settings_no_delete BEFORE DELETE ON settings_revisions
BEGIN SELECT RAISE(ABORT, 'immutable settings revision'); END;

CREATE TRIGGER settings_append BEFORE INSERT ON settings_revisions
WHEN NEW.revision != (SELECT COALESCE(MAX(revision),1)+1 FROM settings_revisions)
 OR EXISTS (SELECT 1 FROM settings_revisions WHERE user_id=NEW.user_id AND key_digest=NEW.key_digest)
BEGIN SELECT RAISE(ABORT, 'invalid settings revision'); END;
