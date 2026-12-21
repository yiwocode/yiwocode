CREATE TABLE worktree_attempts (
    attempt_id BLOB PRIMARY KEY NOT NULL CHECK(length(attempt_id)=16),
    recorded_at INTEGER NOT NULL,
    server_id TEXT NOT NULL,
    user_id TEXT NOT NULL REFERENCES users(user_id),
    device_id BLOB NOT NULL CHECK(length(device_id)=16),
    request_digest BLOB NOT NULL CHECK(length(request_digest)=32),
    project_id TEXT NOT NULL REFERENCES projects(project_id),
    workspace_id TEXT NOT NULL CHECK(length(workspace_id)=32 AND workspace_id NOT GLOB '*[^0-9a-f]*'),
    action TEXT NOT NULL CHECK(action IN ('create','remove')),
    branch TEXT NOT NULL CHECK(length(branch) BETWEEN 1 AND 128),
    oid TEXT NOT NULL CHECK(length(oid)=40),
    repository_identity TEXT NOT NULL,
    tree_identity TEXT NOT NULL,
    admin_identity TEXT NOT NULL,
    manifest BLOB NOT NULL CHECK(length(manifest)=32),
    UNIQUE(user_id,request_digest)
) STRICT;

CREATE TABLE worktree_results (
    attempt_id BLOB PRIMARY KEY NOT NULL REFERENCES worktree_attempts(attempt_id),
    recorded_at INTEGER NOT NULL,
    outcome TEXT NOT NULL CHECK(outcome IN ('success','rejected'))
) STRICT;

CREATE VIEW managed_worktrees AS
SELECT a.* FROM worktree_attempts a JOIN worktree_results r USING(attempt_id)
WHERE a.action='create' AND r.outcome='success' AND NOT EXISTS (
    SELECT 1 FROM worktree_attempts b JOIN worktree_results s USING(attempt_id)
    WHERE b.workspace_id=a.workspace_id AND b.action='remove' AND s.outcome='success'
);

CREATE TRIGGER worktree_attempts_no_update BEFORE UPDATE ON worktree_attempts
BEGIN SELECT RAISE(ABORT, 'immutable worktree audit'); END;

CREATE TRIGGER worktree_attempts_no_delete BEFORE DELETE ON worktree_attempts
BEGIN SELECT RAISE(ABORT, 'immutable worktree audit'); END;

CREATE TRIGGER worktree_attempts_no_insert BEFORE INSERT ON worktree_attempts
WHEN EXISTS (SELECT 1 FROM worktree_attempts WHERE rowid=NEW.rowid OR attempt_id=NEW.attempt_id OR (user_id=NEW.user_id AND request_digest=NEW.request_digest))
BEGIN SELECT RAISE(ABORT, 'immutable worktree audit'); END;

CREATE TRIGGER worktree_results_no_update BEFORE UPDATE ON worktree_results
BEGIN SELECT RAISE(ABORT, 'immutable worktree audit'); END;

CREATE TRIGGER worktree_results_no_delete BEFORE DELETE ON worktree_results
BEGIN SELECT RAISE(ABORT, 'immutable worktree audit'); END;

CREATE TRIGGER worktree_results_no_insert BEFORE INSERT ON worktree_results
WHEN EXISTS (SELECT 1 FROM worktree_results WHERE rowid=NEW.rowid OR attempt_id=NEW.attempt_id)
BEGIN SELECT RAISE(ABORT, 'immutable worktree audit'); END;
