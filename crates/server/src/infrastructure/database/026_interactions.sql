CREATE TABLE session_controls (
    session_id TEXT NOT NULL,
    acl_revision INTEGER NOT NULL,
    approve INTEGER NOT NULL CHECK(approve IN (0,1)),
    PRIMARY KEY(session_id,acl_revision),
    FOREIGN KEY(session_id,acl_revision) REFERENCES session_shares(session_id,acl_revision)
) STRICT;

CREATE TRIGGER control_no_replace BEFORE INSERT ON session_controls
WHEN EXISTS(SELECT 1 FROM session_controls WHERE rowid=NEW.rowid
    OR (session_id=NEW.session_id AND acl_revision=NEW.acl_revision))
BEGIN SELECT RAISE(ABORT, 'immutable control grant'); END;

CREATE TRIGGER control_no_update BEFORE UPDATE ON session_controls
BEGIN SELECT RAISE(ABORT, 'immutable control grant'); END;

CREATE TRIGGER control_no_delete BEFORE DELETE ON session_controls
BEGIN SELECT RAISE(ABORT, 'immutable control grant'); END;

CREATE VIEW current_responders AS
SELECT s.session_id,s.owner_id AS target_id,1 AS acl_revision,1 AS approve
FROM sessions s JOIN workspaces w USING(workspace_id) JOIN projects p USING(project_id)
JOIN users u ON u.user_id=s.owner_id AND u.role<>'Viewer'
JOIN password_policy policy ON policy.user_id=u.user_id AND policy.disabled=0
WHERE (s.profile_id='mock' OR s.profile_id GLOB 'mock-*') AND p.removed=0
AND (s.owner_id=p.owner_id OR EXISTS(SELECT 1 FROM project_members m WHERE m.project_id=p.project_id
    AND m.user_id=s.owner_id AND m.scope IN ('execute','executeAndGitWrite')))
UNION ALL
SELECT v.session_id,v.target_id,v.acl_revision,c.approve FROM current_session_views v
JOIN session_controls c USING(session_id,acl_revision)
JOIN session_shares a USING(session_id,acl_revision,target_id)
JOIN users u ON u.user_id=v.target_id AND u.role<>'Viewer'
JOIN sessions s USING(session_id) JOIN workspaces w USING(workspace_id) JOIN projects p USING(project_id)
WHERE (s.profile_id='mock' OR s.profile_id GLOB 'mock-*')
AND (v.target_id=p.owner_id OR EXISTS(SELECT 1 FROM project_members m WHERE m.project_id=p.project_id
    AND m.user_id=v.target_id AND m.scope IN ('execute','executeAndGitWrite')))
AND NOT EXISTS(SELECT 1 FROM membership_audit m WHERE m.project_id=p.project_id AND m.target_id=v.target_id
    AND m.acl_revision>a.project_revision AND m.scope IN ('view','gitWrite'));

CREATE TABLE interaction_requests (
    request_id TEXT PRIMARY KEY NOT NULL CHECK(length(request_id)=32),
    command_id TEXT NOT NULL REFERENCES dispatch_attempts(command_id),
    generation INTEGER NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('approval','input')),
    response_id TEXT UNIQUE REFERENCES commands(command_id),
    grant_revision INTEGER,
    attempted_at INTEGER,
    state TEXT NOT NULL CHECK(state IN ('pending','accepted','attempting','completed','unknown','cancelled')),
    UNIQUE(command_id,kind),
    FOREIGN KEY(command_id,generation) REFERENCES dispatch_claims(command_id,generation),
    CHECK((response_id IS NULL)=(grant_revision IS NULL)),
    CHECK((attempted_at IS NOT NULL)=(state IN ('attempting','completed','unknown'))),
    CHECK(state='cancelled' OR (state='pending')=(response_id IS NULL))
) STRICT;

CREATE TRIGGER request_no_replace BEFORE INSERT ON interaction_requests
WHEN NEW.state<>'pending' OR EXISTS(SELECT 1 FROM interaction_requests WHERE rowid=NEW.rowid
    OR request_id=NEW.request_id OR (command_id=NEW.command_id AND kind=NEW.kind))
BEGIN SELECT RAISE(ABORT, 'immutable interaction'); END;

CREATE TRIGGER request_no_delete BEFORE DELETE ON interaction_requests
BEGIN SELECT RAISE(ABORT, 'immutable interaction'); END;

CREATE TRIGGER request_transition BEFORE UPDATE ON interaction_requests
WHEN NEW.request_id<>OLD.request_id OR NEW.kind<>OLD.kind OR NEW.command_id<>OLD.command_id
    OR NEW.generation<>OLD.generation OR (OLD.response_id IS NOT NULL AND
    (NEW.response_id IS NOT OLD.response_id OR NEW.grant_revision IS NOT OLD.grant_revision))
    OR (OLD.attempted_at IS NOT NULL AND NEW.attempted_at IS NOT OLD.attempted_at)
    OR NOT ((OLD.state='pending' AND NEW.state IN ('accepted','cancelled'))
        OR (OLD.state='accepted' AND NEW.state IN ('attempting','cancelled'))
        OR (OLD.state='attempting' AND NEW.state IN ('completed','unknown')))
BEGIN SELECT RAISE(ABORT, 'invalid interaction transition'); END;

CREATE VIEW live_requests AS
SELECT r.*,t.turn_id,t.session_id,b.binding_id FROM interaction_requests r
JOIN turns t USING(command_id) JOIN outbox o USING(command_id)
JOIN commands c USING(command_id) JOIN bindings b ON b.binding_id=c.binding_id AND b.session_id=t.session_id
JOIN dispatch_attempts a USING(command_id,generation) JOIN dispatch_claims d USING(command_id,generation)
JOIN native_leases n ON n.binding_id=b.binding_id AND n.namespace=b.namespace AND n.native_id=b.native_id
    AND n.generation=r.generation AND n.holder=d.holder
WHERE o.state='attempting' AND t.state IN ('waiting_approval','waiting_input')
    AND b.namespace='mock-local' AND b.native_id=t.session_id AND r.state='pending';
