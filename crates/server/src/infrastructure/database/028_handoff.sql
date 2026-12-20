CREATE TABLE handoff_holds (
    session_id TEXT PRIMARY KEY NOT NULL REFERENCES sessions(session_id),
    revision INTEGER NOT NULL CHECK(revision BETWEEN 2 AND 9007199254740990),
    token_hash BLOB NOT NULL UNIQUE CHECK(length(token_hash)=32),
    digest BLOB NOT NULL CHECK(length(digest)=32),
    user_id TEXT NOT NULL REFERENCES users(user_id),
    device_id BLOB NOT NULL CHECK(length(device_id)=16),
    login_id BLOB NOT NULL CHECK(length(login_id)=16),
    source_binding TEXT NOT NULL REFERENCES bindings(binding_id),
    project_id TEXT NOT NULL REFERENCES projects(project_id),
    project_revision INTEGER NOT NULL CHECK(project_revision>0),
    acl_revision INTEGER NOT NULL CHECK(acl_revision>0),
    share_revision INTEGER NOT NULL CHECK(share_revision>0),
    target_profile TEXT NOT NULL,
    target_revision INTEGER NOT NULL CHECK(target_revision>0),
    mode TEXT NOT NULL CHECK(mode IN ('Empty','Summary','Full')),
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL CHECK(expires_at>created_at AND expires_at<=created_at+90)
) STRICT;

CREATE TABLE handoff_log (
    session_id TEXT NOT NULL REFERENCES sessions(session_id),
    revision INTEGER NOT NULL CHECK(revision BETWEEN 2 AND 9007199254740991),
    user_id TEXT NOT NULL REFERENCES users(user_id),
    device_id BLOB NOT NULL CHECK(length(device_id)=16),
    action TEXT NOT NULL CHECK(action IN ('previewed','cancelled','invalidated','expired','restart','confirmed')),
    recorded_at INTEGER NOT NULL,
    PRIMARY KEY(session_id,revision)
) STRICT;

CREATE TRIGGER handoff_log_no_update BEFORE UPDATE ON handoff_log
BEGIN SELECT RAISE(ABORT, 'immutable handoff record'); END;

CREATE TRIGGER handoff_log_no_delete BEFORE DELETE ON handoff_log
BEGIN SELECT RAISE(ABORT, 'immutable handoff record'); END;

CREATE TRIGGER handoff_log_no_replace BEFORE INSERT ON handoff_log
WHEN EXISTS (SELECT 1 FROM handoff_log WHERE rowid=NEW.rowid OR (session_id=NEW.session_id AND revision=NEW.revision))
BEGIN SELECT RAISE(ABORT, 'immutable handoff record'); END;

CREATE VIEW available_dispatch AS
SELECT session_id,command_id,login_id,namespace,profile_id,arrival,position FROM dispatch_candidates c
WHERE NOT EXISTS(SELECT 1 FROM handoff_holds h WHERE h.session_id=c.session_id);
