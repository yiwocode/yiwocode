CREATE TABLE projects (
    project_id TEXT PRIMARY KEY NOT NULL CHECK (length(project_id)=32),
    owner_id TEXT NOT NULL REFERENCES users(user_id),
    name TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 128),
    parent_identity TEXT NOT NULL,
    root TEXT NOT NULL,
    root_identity TEXT NOT NULL,
    revision INTEGER NOT NULL DEFAULT 1 CHECK (revision>0),
    removed INTEGER NOT NULL DEFAULT 0 CHECK (removed IN (0,1)),
    create_key TEXT NOT NULL,
    remove_key TEXT,
    UNIQUE(owner_id,create_key),
    CHECK ((removed=0 AND remove_key IS NULL) OR (removed=1 AND remove_key IS NOT NULL))
) STRICT;

CREATE UNIQUE INDEX active_root ON projects(root_identity) WHERE removed=0;

CREATE UNIQUE INDEX active_path ON projects(parent_identity,root) WHERE removed=0;

CREATE TABLE workspaces (
    workspace_id TEXT PRIMARY KEY NOT NULL CHECK (length(workspace_id)=32),
    project_id TEXT NOT NULL REFERENCES projects(project_id),
    is_default INTEGER NOT NULL CHECK (is_default IN (0,1))
) STRICT;

CREATE UNIQUE INDEX default_workspace ON workspaces(project_id) WHERE is_default=1;

CREATE TABLE project_audit (
    event_id BLOB PRIMARY KEY NOT NULL CHECK(length(event_id)=16),
    recorded_at INTEGER NOT NULL,
    server_id TEXT NOT NULL,
    user_id TEXT NOT NULL,
    device_id BLOB NOT NULL CHECK(length(device_id)=16),
    request_id BLOB NOT NULL CHECK(length(request_id)=16),
    action TEXT NOT NULL CHECK(action IN ('project.register','project.remove')),
    project_id TEXT NOT NULL REFERENCES projects(project_id),
    outcome TEXT NOT NULL CHECK(outcome='success')
) STRICT;

CREATE TRIGGER project_audit_no_update BEFORE UPDATE ON project_audit
BEGIN SELECT RAISE(ABORT, 'immutable audit record'); END;

CREATE TRIGGER project_audit_no_delete BEFORE DELETE ON project_audit
BEGIN SELECT RAISE(ABORT, 'immutable audit record'); END;

CREATE TRIGGER project_audit_no_replace BEFORE INSERT ON project_audit
WHEN EXISTS (SELECT 1 FROM project_audit WHERE event_id=NEW.event_id OR rowid=NEW.rowid)
BEGIN SELECT RAISE(ABORT, 'immutable audit record'); END;
