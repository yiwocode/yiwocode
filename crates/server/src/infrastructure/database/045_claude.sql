ALTER TABLE coding_opens RENAME TO prior_opens;

CREATE TABLE coding_opens (
    session_id TEXT PRIMARY KEY NOT NULL CHECK(length(session_id)=32),
    owner_id TEXT NOT NULL REFERENCES users(user_id),
    device_id BLOB NOT NULL CHECK(length(device_id)=16),
    create_key BLOB NOT NULL CHECK(length(create_key)=32),
    workspace_id TEXT NOT NULL REFERENCES workspaces(workspace_id),
    profile_id TEXT NOT NULL CHECK(profile_id IN ('codex','codex-1','codex-2','rpi','claude')),
    profile_revision INTEGER NOT NULL CHECK(profile_revision>=1),
    model TEXT NOT NULL CHECK(length(model) BETWEEN 1 AND 128),
    effort TEXT NOT NULL CHECK(length(effort) BETWEEN 1 AND 32),
    acl_revision INTEGER NOT NULL CHECK(acl_revision>=1),
    attempted_at INTEGER NOT NULL,
    UNIQUE(owner_id,create_key)
) STRICT;

INSERT INTO coding_opens SELECT * FROM prior_opens;

DROP TABLE prior_opens;

CREATE TRIGGER coding_opens_no_replace BEFORE INSERT ON coding_opens
WHEN EXISTS(SELECT 1 FROM coding_opens WHERE rowid=NEW.rowid OR session_id=NEW.session_id OR (owner_id=NEW.owner_id AND create_key=NEW.create_key))
BEGIN SELECT RAISE(ABORT, 'immutable coding record'); END;

CREATE TRIGGER coding_opens_no_update BEFORE UPDATE ON coding_opens
BEGIN SELECT RAISE(ABORT, 'immutable coding record'); END;

CREATE TRIGGER coding_opens_no_delete BEFORE DELETE ON coding_opens
BEGIN SELECT RAISE(ABORT, 'immutable coding record'); END;

CREATE UNIQUE INDEX claude_threads ON bindings(native_id) WHERE namespace='claude-native';

DROP TRIGGER session_initial_binding;

CREATE TRIGGER session_initial_binding AFTER INSERT ON sessions
WHEN NEW.profile_id NOT IN ('rpi-history','codex','codex-1','codex-2','rpi','claude')
BEGIN
    INSERT INTO bindings(binding_id,session_id,profile_id,profile_revision,model,namespace,native_id)
    VALUES(lower(hex(randomblob(16))),NEW.session_id,NEW.profile_id,NEW.profile_revision,NEW.model,
        CASE NEW.profile_id WHEN 'mock' THEN 'mock-local' WHEN 'rpi-probe' THEN 'rpi-isolated' WHEN 'rpi-test' THEN 'rpi-offline'
        ELSE (SELECT 'mock-local' FROM current_profiles p JOIN workspaces w USING(project_id)
              WHERE w.workspace_id=NEW.workspace_id AND p.profile_id=NEW.profile_id
              AND p.revision=NEW.profile_revision AND p.model=NEW.model AND p.executable='mock') END,NEW.session_id);
END;

DROP VIEW live_requests;

CREATE VIEW live_requests AS
SELECT r.*,t.turn_id,t.session_id,b.binding_id FROM interaction_requests r
JOIN turns t USING(command_id) JOIN outbox o USING(command_id)
JOIN commands c USING(command_id) JOIN active_bindings b ON b.binding_id=c.binding_id AND b.session_id=t.session_id
JOIN dispatch_attempts a USING(command_id,generation) JOIN dispatch_claims d USING(command_id,generation)
JOIN native_leases n ON n.binding_id=b.binding_id AND n.namespace=b.namespace AND n.native_id=b.native_id
    AND n.generation=r.generation AND n.holder=d.holder
WHERE o.state='attempting' AND t.state IN ('waiting_approval','waiting_input')
    AND ((b.namespace='mock-local' AND b.native_id=CASE b.since_revision WHEN 1 THEN t.session_id ELSE b.binding_id END)
    OR (b.namespace IN ('codex-native','claude-native') AND r.kind='approval' AND EXISTS(SELECT 1 FROM coding_approvals a WHERE a.request_id=r.request_id))
    OR (b.namespace='codex-native' AND r.kind='input' AND t.state='waiting_input'
        AND EXISTS(SELECT 1 FROM coding_inputs i WHERE i.request_id=r.request_id))) AND r.state='pending';

DROP VIEW current_responders;

CREATE VIEW current_responders AS
SELECT s.session_id,s.owner_id AS target_id,1 AS acl_revision,1 AS approve
FROM sessions s JOIN workspaces w USING(workspace_id) JOIN projects p USING(project_id)
JOIN users u ON u.user_id=s.owner_id AND u.role<>'Viewer'
JOIN password_policy policy ON policy.user_id=u.user_id AND policy.disabled=0
WHERE (s.profile_id IN ('mock','codex','codex-1','codex-2','claude') OR s.profile_id GLOB 'mock-*') AND p.removed=0
AND (w.is_default=1 OR EXISTS (SELECT 1 FROM managed_worktrees t
    WHERE t.workspace_id=w.workspace_id AND t.project_id=p.project_id
    AND (p.owner_id=s.owner_id OR t.user_id=s.owner_id)))
AND (s.owner_id=p.owner_id OR EXISTS(SELECT 1 FROM project_members m WHERE m.project_id=p.project_id
    AND m.user_id=s.owner_id AND (m.scope='executeAndGitWrite' OR (w.is_default=1 AND m.scope='execute'))))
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
