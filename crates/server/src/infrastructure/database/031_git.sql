CREATE TABLE git_previews (
    preview_id TEXT NOT NULL PRIMARY KEY CHECK(length(preview_id)=32),
    user_id TEXT NOT NULL REFERENCES users(user_id),
    device_id BLOB NOT NULL CHECK(length(device_id)=16),
    login_id BLOB NOT NULL,
    workspace_id TEXT NOT NULL REFERENCES workspaces(workspace_id),
    key_digest BLOB NOT NULL CHECK(length(key_digest)=32),
    plan_digest BLOB NOT NULL CHECK(length(plan_digest)=32),
    observation BLOB NOT NULL CHECK(length(observation)=32),
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL CHECK(expires_at>created_at),
    UNIQUE(user_id,key_digest)
) STRICT;

CREATE TABLE git_attempts (
    attempt_id BLOB NOT NULL PRIMARY KEY CHECK(length(attempt_id)=16),
    preview_id TEXT NOT NULL UNIQUE CHECK(length(preview_id)=32),
    recorded_at INTEGER NOT NULL,
    server_id TEXT NOT NULL,
    user_id TEXT NOT NULL REFERENCES users(user_id),
    device_id BLOB NOT NULL CHECK(length(device_id)=16),
    workspace_id TEXT NOT NULL REFERENCES workspaces(workspace_id),
    key_digest BLOB NOT NULL CHECK(length(key_digest)=32),
    plan_digest BLOB NOT NULL CHECK(length(plan_digest)=32),
    observation BLOB NOT NULL CHECK(length(observation)=32),
    action TEXT NOT NULL CHECK(action IN ('branchCreate','branchSwitch','stage','unstage','commit')),
    revision INTEGER NOT NULL CHECK(revision BETWEEN 0 AND 9007199254740991),
    UNIQUE(user_id,key_digest)
) STRICT;

CREATE TABLE git_results (
    attempt_id BLOB NOT NULL PRIMARY KEY REFERENCES git_attempts(attempt_id),
    recorded_at INTEGER NOT NULL,
    outcome TEXT NOT NULL CHECK(outcome IN ('failed','completed')),
    commit_id TEXT CHECK(length(commit_id)=40)
) STRICT;

CREATE TRIGGER git_attempts_no_delete BEFORE DELETE ON git_attempts
BEGIN SELECT RAISE(ABORT, 'immutable git attempt'); END;

CREATE TRIGGER git_attempts_no_update BEFORE UPDATE ON git_attempts
BEGIN SELECT RAISE(ABORT, 'immutable git attempt'); END;

CREATE TRIGGER git_attempts_no_replace BEFORE INSERT ON git_attempts
WHEN EXISTS (SELECT 1 FROM git_attempts WHERE rowid=NEW.rowid OR attempt_id=NEW.attempt_id OR preview_id=NEW.preview_id OR (user_id=NEW.user_id AND key_digest=NEW.key_digest))
BEGIN SELECT RAISE(ABORT, 'immutable git attempt'); END;

CREATE TRIGGER git_results_no_delete BEFORE DELETE ON git_results
BEGIN SELECT RAISE(ABORT, 'immutable git outcome'); END;

CREATE TRIGGER git_results_no_update BEFORE UPDATE ON git_results
BEGIN SELECT RAISE(ABORT, 'immutable git outcome'); END;

CREATE TRIGGER git_results_no_replace BEFORE INSERT ON git_results
WHEN EXISTS (SELECT 1 FROM git_results WHERE rowid=NEW.rowid OR attempt_id=NEW.attempt_id)
BEGIN SELECT RAISE(ABORT, 'immutable git outcome'); END;
