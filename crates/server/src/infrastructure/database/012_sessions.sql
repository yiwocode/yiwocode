CREATE TABLE sessions (
    session_id TEXT PRIMARY KEY NOT NULL CHECK(length(session_id)=32 AND session_id NOT GLOB '*[^0-9a-f]*'),
    owner_id TEXT NOT NULL REFERENCES users(user_id),
    workspace_id TEXT NOT NULL REFERENCES workspaces(workspace_id) CHECK(length(workspace_id)=32 AND workspace_id NOT GLOB '*[^0-9a-f]*'),
    title TEXT NOT NULL CHECK(length(title) BETWEEN 1 AND 128),
    profile_id TEXT NOT NULL,
    profile_revision INTEGER NOT NULL CHECK(profile_revision>0),
    model TEXT NOT NULL,
    revision INTEGER NOT NULL DEFAULT 1 CHECK(revision BETWEEN 1 AND 9007199254740991),
    last_seq INTEGER NOT NULL DEFAULT 0 CHECK(last_seq BETWEEN 0 AND 9007199254740991),
    created_at INTEGER NOT NULL,
    create_key BLOB NOT NULL CHECK(length(create_key)=32),
    UNIQUE(owner_id,create_key)
) STRICT;

CREATE INDEX sessions_owner ON sessions(owner_id,session_id);

CREATE INDEX sessions_workspace ON sessions(owner_id,workspace_id,session_id);

CREATE TABLE session_creation_audit (
    session_id TEXT PRIMARY KEY NOT NULL REFERENCES sessions(session_id),
    event_id BLOB NOT NULL UNIQUE CHECK(length(event_id)=16),
    request_id BLOB NOT NULL UNIQUE CHECK(length(request_id)=16),
    recorded_at INTEGER NOT NULL,
    server_id TEXT NOT NULL,
    user_id TEXT NOT NULL REFERENCES users(user_id),
    device_id BLOB NOT NULL CHECK(length(device_id)=16),
    action TEXT NOT NULL CHECK(action='session.create'),
    outcome TEXT NOT NULL CHECK(outcome='success'),
    reason TEXT NOT NULL CHECK(reason='private')
) STRICT;

CREATE TRIGGER session_creation_no_update BEFORE UPDATE ON session_creation_audit
BEGIN SELECT RAISE(ABORT, 'immutable audit record'); END;

CREATE TRIGGER session_creation_no_delete BEFORE DELETE ON session_creation_audit
BEGIN SELECT RAISE(ABORT, 'immutable audit record'); END;

CREATE TRIGGER session_creation_no_replace BEFORE INSERT ON session_creation_audit
WHEN EXISTS (SELECT 1 FROM session_creation_audit WHERE rowid=NEW.rowid OR request_id=NEW.request_id
    OR event_id=NEW.event_id OR session_id=NEW.session_id)
BEGIN SELECT RAISE(ABORT, 'immutable audit record'); END;
