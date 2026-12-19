CREATE TABLE project_ancestors (
    project_id TEXT NOT NULL REFERENCES projects(project_id),
    identity TEXT NOT NULL,
    PRIMARY KEY(project_id,identity)
) STRICT;

CREATE TABLE project_members (
    project_id TEXT NOT NULL REFERENCES projects(project_id),
    user_id TEXT NOT NULL REFERENCES users(user_id),
    scope TEXT NOT NULL CHECK(scope IN ('view','execute','gitWrite','executeAndGitWrite')),
    PRIMARY KEY(project_id,user_id)
) STRICT;

CREATE TABLE membership_audit (
    project_id TEXT NOT NULL REFERENCES projects(project_id),
    acl_revision INTEGER NOT NULL CHECK(acl_revision>1),
    user_id TEXT NOT NULL REFERENCES users(user_id),
    target_id TEXT NOT NULL REFERENCES users(user_id),
    device_id BLOB NOT NULL CHECK(length(device_id)=16),
    recorded_at INTEGER NOT NULL,
    server_id TEXT NOT NULL,
    event_id BLOB NOT NULL UNIQUE CHECK(length(event_id)=16),
    reason TEXT NOT NULL CHECK(reason='owner_change'),
    request_id BLOB NOT NULL UNIQUE CHECK(length(request_id)=16),
    request_key BLOB NOT NULL CHECK(length(request_key)=32),
    action TEXT NOT NULL CHECK(action IN ('project.grant','project.revoke')),
    scope TEXT CHECK(scope IN ('view','execute','gitWrite','executeAndGitWrite')),
    outcome TEXT NOT NULL CHECK(outcome='success'),
    CHECK((scope IS NULL)=(action='project.revoke')),
    PRIMARY KEY(project_id,acl_revision),
    UNIQUE(project_id,user_id,request_key)
) STRICT;

CREATE TRIGGER membership_no_update BEFORE UPDATE ON membership_audit
BEGIN SELECT RAISE(ABORT, 'immutable audit record'); END;

CREATE TRIGGER membership_no_delete BEFORE DELETE ON membership_audit
BEGIN SELECT RAISE(ABORT, 'immutable audit record'); END;

CREATE TRIGGER membership_no_replace BEFORE INSERT ON membership_audit
WHEN EXISTS (SELECT 1 FROM membership_audit WHERE rowid=NEW.rowid OR request_id=NEW.request_id OR event_id=NEW.event_id
    OR (project_id=NEW.project_id AND (acl_revision=NEW.acl_revision
    OR (user_id=NEW.user_id AND request_key=NEW.request_key))))
BEGIN SELECT RAISE(ABORT, 'immutable audit record'); END;
