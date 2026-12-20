CREATE TABLE session_shares (
    session_id TEXT NOT NULL REFERENCES sessions(session_id),
    acl_revision INTEGER NOT NULL CHECK(acl_revision BETWEEN 2 AND 9007199254740991),
    project_revision INTEGER NOT NULL CHECK(project_revision>0),
    user_id TEXT NOT NULL REFERENCES users(user_id),
    target_id TEXT NOT NULL REFERENCES users(user_id),
    owner_version INTEGER NOT NULL CHECK(owner_version>0),
    target_version INTEGER NOT NULL CHECK(target_version>0),
    action TEXT NOT NULL CHECK(action IN ('share.view','share.revoke')),
    event_id BLOB NOT NULL UNIQUE CHECK(length(event_id)=16),
    request_id BLOB NOT NULL UNIQUE CHECK(length(request_id)=16),
    request_key BLOB NOT NULL CHECK(length(request_key)=32),
    outcome TEXT NOT NULL CHECK(outcome='success'),
    server_id TEXT NOT NULL,
    device_id BLOB NOT NULL CHECK(length(device_id)=16),
    recorded_at INTEGER NOT NULL,
    CHECK(user_id<>target_id),
    PRIMARY KEY(session_id,acl_revision),
    UNIQUE(session_id,user_id,request_key)
) STRICT;

CREATE INDEX share_history ON session_shares(session_id,target_id,acl_revision);

CREATE INDEX share_recipient ON session_shares(target_id,session_id);

CREATE TRIGGER share_no_replace BEFORE INSERT ON session_shares
WHEN EXISTS (SELECT 1 FROM session_shares WHERE rowid=NEW.rowid OR request_id=NEW.request_id
    OR event_id=NEW.event_id OR (session_id=NEW.session_id AND (acl_revision=NEW.acl_revision
    OR (user_id=NEW.user_id AND request_key=NEW.request_key))))
BEGIN SELECT RAISE(ABORT, 'immutable session share'); END;

CREATE TRIGGER share_no_update BEFORE UPDATE ON session_shares
BEGIN SELECT RAISE(ABORT, 'immutable session share'); END;

CREATE TRIGGER share_no_delete BEFORE DELETE ON session_shares
BEGIN SELECT RAISE(ABORT, 'immutable session share'); END;

CREATE VIEW current_session_views AS
SELECT a.session_id,a.target_id,a.acl_revision
FROM session_shares a
JOIN sessions s ON s.session_id=a.session_id AND s.owner_id=a.user_id
JOIN workspaces w ON w.workspace_id=s.workspace_id
JOIN projects p ON p.project_id=w.project_id AND p.removed=0
JOIN users owner ON owner.user_id=a.user_id AND owner.credential_version=a.owner_version AND owner.role<>'Viewer'
JOIN users target ON target.user_id=a.target_id AND target.credential_version=a.target_version
JOIN password_policy op ON op.user_id=a.user_id AND op.disabled=0
JOIN password_policy tp ON tp.user_id=a.target_id AND tp.disabled=0
WHERE a.action='share.view'
AND (s.profile_id='mock' OR s.profile_id GLOB 'mock-*'
    OR (s.profile_id='rpi-history' AND owner.role='Admin' AND s.owner_id=p.owner_id))
AND (p.owner_id=a.user_id OR EXISTS (SELECT 1 FROM project_members m WHERE m.project_id=w.project_id AND m.user_id=a.user_id
     AND m.scope IN ('execute','executeAndGitWrite')))
AND (p.owner_id=a.target_id OR EXISTS (SELECT 1 FROM project_members m WHERE m.project_id=w.project_id AND m.user_id=a.target_id))
AND a.acl_revision=(SELECT max(x.acl_revision) FROM session_shares x
    WHERE x.session_id=a.session_id AND x.target_id=a.target_id)
AND NOT EXISTS (SELECT 1 FROM membership_audit m WHERE m.project_id=w.project_id
    AND m.acl_revision>a.project_revision AND ((m.action='project.revoke' AND m.target_id IN (a.user_id,a.target_id))
    OR (m.target_id=a.user_id AND m.scope IN ('view','gitWrite'))));
