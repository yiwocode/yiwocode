CREATE TABLE coding_opens (
    session_id TEXT PRIMARY KEY NOT NULL CHECK(length(session_id)=32),
    owner_id TEXT NOT NULL REFERENCES users(user_id),
    device_id BLOB NOT NULL CHECK(length(device_id)=16),
    create_key BLOB NOT NULL CHECK(length(create_key)=32),
    workspace_id TEXT NOT NULL REFERENCES workspaces(workspace_id),
    profile_id TEXT NOT NULL CHECK(profile_id IN ('codex','codex-1','codex-2')),
    profile_revision INTEGER NOT NULL CHECK(profile_revision>=1),
    model TEXT NOT NULL CHECK(length(model) BETWEEN 1 AND 128),
    effort TEXT NOT NULL CHECK(length(effort) BETWEEN 1 AND 32),
    acl_revision INTEGER NOT NULL CHECK(acl_revision>=1),
    attempted_at INTEGER NOT NULL,
    UNIQUE(owner_id,create_key)
) STRICT;

CREATE UNIQUE INDEX coding_threads ON bindings(native_id) WHERE namespace='codex-native';

CREATE TABLE coding_turns (
    command_id TEXT PRIMARY KEY NOT NULL REFERENCES dispatch_attempts(command_id),
    native_turn TEXT NOT NULL UNIQUE CHECK(length(native_turn) BETWEEN 1 AND 128)
) STRICT;

DROP TRIGGER session_initial_binding;

CREATE TRIGGER session_initial_binding AFTER INSERT ON sessions
WHEN NEW.profile_id NOT IN ('rpi-history','codex','codex-1','codex-2')
BEGIN
    INSERT INTO bindings(binding_id,session_id,profile_id,profile_revision,model,namespace,native_id)
    VALUES(lower(hex(randomblob(16))),NEW.session_id,NEW.profile_id,NEW.profile_revision,NEW.model,
        CASE NEW.profile_id WHEN 'mock' THEN 'mock-local' WHEN 'rpi-probe' THEN 'rpi-isolated' WHEN 'rpi-test' THEN 'rpi-offline'
        ELSE (SELECT 'mock-local' FROM current_profiles p JOIN workspaces w USING(project_id)
              WHERE w.workspace_id=NEW.workspace_id AND p.profile_id=NEW.profile_id
              AND p.revision=NEW.profile_revision AND p.model=NEW.model AND p.executable='mock') END,NEW.session_id);
END;

DROP VIEW live_requests;

DROP VIEW current_responders;

DROP TRIGGER approval_deadline_no_replace;

CREATE TABLE request_copy AS SELECT * FROM interaction_requests;

DROP TABLE interaction_requests;

CREATE TABLE interaction_requests (
    request_id TEXT PRIMARY KEY NOT NULL CHECK(length(request_id)=32),
    command_id TEXT NOT NULL REFERENCES dispatch_attempts(command_id),
    generation INTEGER NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('approval','input')),
    response_id TEXT UNIQUE REFERENCES commands(command_id),
    grant_revision INTEGER,
    attempted_at INTEGER,
    state TEXT NOT NULL CHECK(state IN ('pending','accepted','attempting','completed','unknown','cancelled')),
    FOREIGN KEY(command_id,generation) REFERENCES dispatch_claims(command_id,generation),
    CHECK((response_id IS NULL)=(grant_revision IS NULL)),
    CHECK((attempted_at IS NOT NULL)=(state IN ('attempting','completed','unknown'))),
    CHECK(state='cancelled' OR (state='pending')=(response_id IS NULL))
) STRICT;

INSERT INTO interaction_requests SELECT * FROM request_copy;

DROP TABLE request_copy;

CREATE UNIQUE INDEX pending_request ON interaction_requests(command_id,kind) WHERE state IN ('pending','accepted','attempting');

CREATE INDEX requests_by_command ON interaction_requests(command_id);

CREATE TRIGGER request_no_replace BEFORE INSERT ON interaction_requests
WHEN NEW.state<>'pending' OR EXISTS(SELECT 1 FROM interaction_requests WHERE rowid=NEW.rowid
    OR request_id=NEW.request_id OR (NEW.response_id IS NOT NULL AND response_id=NEW.response_id) OR (command_id=NEW.command_id AND kind=NEW.kind AND state IN ('pending','accepted','attempting')))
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

CREATE TRIGGER approval_deadline_no_replace BEFORE INSERT ON approval_deadlines
WHEN EXISTS(SELECT 1 FROM approval_deadlines WHERE command_id=NEW.command_id OR rowid=NEW.rowid)
    OR NOT EXISTS(SELECT 1 FROM interaction_requests WHERE command_id=NEW.command_id AND kind='approval' AND state='pending')
BEGIN SELECT RAISE(ABORT, 'invalid approval deadline'); END;

CREATE TABLE coding_approvals (
    request_id TEXT PRIMARY KEY NOT NULL REFERENCES interaction_requests(request_id),
    detail TEXT NOT NULL CHECK(length(detail) BETWEEN 1 AND 16384),
    allow_once INTEGER NOT NULL CHECK(allow_once IN (0,1)),
    expires_at INTEGER
) STRICT;

CREATE VIEW current_responders AS
SELECT s.session_id,s.owner_id AS target_id,1 AS acl_revision,1 AS approve
FROM sessions s JOIN workspaces w USING(workspace_id) JOIN projects p USING(project_id)
JOIN users u ON u.user_id=s.owner_id AND u.role<>'Viewer'
JOIN password_policy policy ON policy.user_id=u.user_id AND policy.disabled=0
WHERE (s.profile_id IN ('mock','codex','codex-1','codex-2') OR s.profile_id GLOB 'mock-*') AND p.removed=0
AND (s.owner_id=p.owner_id OR EXISTS(SELECT 1 FROM project_members m WHERE m.project_id=p.project_id
    AND m.user_id=s.owner_id AND m.scope IN ('execute','executeAndGitWrite')))
UNION ALL
SELECT v.session_id,v.target_id,v.acl_revision,c.approve FROM current_session_views v
JOIN session_controls c USING(session_id,acl_revision)
JOIN active_bindings ab ON ab.session_id=v.session_id AND v.acl_revision>ab.control_floor
JOIN session_shares a USING(session_id,acl_revision,target_id)
JOIN users u ON u.user_id=v.target_id AND u.role<>'Viewer'
JOIN sessions s USING(session_id) JOIN workspaces w USING(workspace_id) JOIN projects p USING(project_id)
WHERE (s.profile_id='mock' OR s.profile_id GLOB 'mock-*')
AND (v.target_id=p.owner_id OR EXISTS(SELECT 1 FROM project_members m WHERE m.project_id=p.project_id
    AND m.user_id=v.target_id AND m.scope IN ('execute','executeAndGitWrite')))
AND NOT EXISTS(SELECT 1 FROM membership_audit m WHERE m.project_id=p.project_id AND m.target_id=v.target_id
    AND m.acl_revision>a.project_revision AND m.scope IN ('view','gitWrite'));

CREATE VIEW live_requests AS
SELECT r.*,t.turn_id,t.session_id,b.binding_id FROM interaction_requests r
JOIN turns t USING(command_id) JOIN outbox o USING(command_id)
JOIN commands c USING(command_id) JOIN active_bindings b ON b.binding_id=c.binding_id AND b.session_id=t.session_id
JOIN dispatch_attempts a USING(command_id,generation) JOIN dispatch_claims d USING(command_id,generation)
JOIN native_leases n ON n.binding_id=b.binding_id AND n.namespace=b.namespace AND n.native_id=b.native_id
    AND n.generation=r.generation AND n.holder=d.holder
WHERE o.state='attempting' AND t.state IN ('waiting_approval','waiting_input')
    AND ((b.namespace='mock-local' AND b.native_id=CASE b.since_revision WHEN 1 THEN t.session_id ELSE b.binding_id END)
    OR (b.namespace='codex-native' AND r.kind='approval' AND EXISTS(SELECT 1 FROM coding_approvals a WHERE a.request_id=r.request_id))) AND r.state='pending';

CREATE TRIGGER coding_opens_no_replace BEFORE INSERT ON coding_opens
WHEN EXISTS(SELECT 1 FROM coding_opens WHERE rowid=NEW.rowid OR session_id=NEW.session_id OR (owner_id=NEW.owner_id AND create_key=NEW.create_key))
BEGIN SELECT RAISE(ABORT, 'immutable coding record'); END;

CREATE TRIGGER coding_opens_no_update BEFORE UPDATE ON coding_opens
BEGIN SELECT RAISE(ABORT, 'immutable coding record'); END;

CREATE TRIGGER coding_opens_no_delete BEFORE DELETE ON coding_opens
BEGIN SELECT RAISE(ABORT, 'immutable coding record'); END;

CREATE TRIGGER coding_turns_no_replace BEFORE INSERT ON coding_turns
WHEN EXISTS(SELECT 1 FROM coding_turns WHERE rowid=NEW.rowid OR command_id=NEW.command_id OR native_turn=NEW.native_turn)
BEGIN SELECT RAISE(ABORT, 'immutable coding record'); END;

CREATE TRIGGER coding_turns_no_update BEFORE UPDATE ON coding_turns
BEGIN SELECT RAISE(ABORT, 'immutable coding record'); END;

CREATE TRIGGER coding_turns_no_delete BEFORE DELETE ON coding_turns
BEGIN SELECT RAISE(ABORT, 'immutable coding record'); END;

CREATE TRIGGER coding_approvals_no_replace BEFORE INSERT ON coding_approvals
WHEN EXISTS(SELECT 1 FROM coding_approvals WHERE rowid=NEW.rowid OR request_id=NEW.request_id)
BEGIN SELECT RAISE(ABORT, 'immutable coding record'); END;

CREATE TRIGGER coding_approvals_no_update BEFORE UPDATE ON coding_approvals
BEGIN SELECT RAISE(ABORT, 'immutable coding record'); END;

CREATE TRIGGER coding_approvals_no_delete BEFORE DELETE ON coding_approvals
BEGIN SELECT RAISE(ABORT, 'immutable coding record'); END;
