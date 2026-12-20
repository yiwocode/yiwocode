PRAGMA defer_foreign_keys=ON;

CREATE TABLE import_copy AS SELECT * FROM history_imports;

DROP TABLE history_imports;

CREATE TABLE binding_copy AS SELECT * FROM bindings;

DROP TABLE bindings;

CREATE TABLE bindings (
    binding_id TEXT PRIMARY KEY NOT NULL CHECK(length(binding_id)=32 AND binding_id NOT GLOB '*[^0-9a-f]*'),
    session_id TEXT NOT NULL REFERENCES sessions(session_id),
    profile_id TEXT NOT NULL,
    profile_revision INTEGER NOT NULL CHECK(profile_revision>0),
    model TEXT NOT NULL,
    namespace TEXT NOT NULL CHECK(length(namespace) BETWEEN 1 AND 128),
    native_id TEXT NOT NULL CHECK(length(native_id) BETWEEN 1 AND 128),
    control_floor INTEGER NOT NULL DEFAULT 1 CHECK(control_floor>0),
    since_revision INTEGER NOT NULL DEFAULT 1 CHECK(since_revision BETWEEN 1 AND 9007199254740991),
    UNIQUE(session_id,since_revision),
    UNIQUE(namespace,native_id,binding_id)
) STRICT;

INSERT INTO bindings(binding_id,session_id,profile_id,profile_revision,model,namespace,native_id)
SELECT binding_id,session_id,profile_id,profile_revision,model,namespace,native_id FROM binding_copy;

DROP TABLE binding_copy;

CREATE TABLE history_imports (
    session_id TEXT PRIMARY KEY NOT NULL,
    project_id TEXT NOT NULL REFERENCES projects(project_id),
    selector TEXT NOT NULL CHECK(length(selector)=64 AND selector NOT GLOB '*[^0-9a-f]*'),
    source_digest BLOB NOT NULL CHECK(length(source_digest)=32),
    item_count INTEGER NOT NULL CHECK(item_count BETWEEN 1 AND 20),
    event_id BLOB NOT NULL UNIQUE CHECK(length(event_id)=16),
    request_id BLOB NOT NULL UNIQUE CHECK(length(request_id)=16),
    request_key BLOB NOT NULL CHECK(length(request_key)=32),
    server_id TEXT NOT NULL,
    user_id TEXT NOT NULL REFERENCES users(user_id),
    device_id BLOB NOT NULL CHECK(length(device_id)=16),
    recorded_at INTEGER NOT NULL,
    action TEXT NOT NULL CHECK(action='history.import'),
    outcome TEXT NOT NULL CHECK(outcome='success'),
    binding_revision INTEGER NOT NULL DEFAULT 1 CHECK(binding_revision=1),
    UNIQUE(project_id,selector),
    FOREIGN KEY(session_id,binding_revision) REFERENCES bindings(session_id,since_revision)
) STRICT;

CREATE TRIGGER history_import_no_replace BEFORE INSERT ON history_imports
WHEN EXISTS (SELECT 1 FROM history_imports WHERE rowid=NEW.rowid OR session_id=NEW.session_id
    OR event_id=NEW.event_id OR request_id=NEW.request_id
    OR (project_id=NEW.project_id AND selector=NEW.selector))
    OR NOT EXISTS (SELECT 1 FROM sessions s JOIN workspaces w USING(workspace_id)
        WHERE s.session_id=NEW.session_id AND s.owner_id=NEW.user_id AND w.project_id=NEW.project_id
        AND s.profile_id='rpi-history')
BEGIN SELECT RAISE(ABORT, 'invalid history association'); END;

CREATE TRIGGER history_import_no_update BEFORE UPDATE ON history_imports
BEGIN SELECT RAISE(ABORT, 'immutable history association'); END;

CREATE TRIGGER history_import_no_delete BEFORE DELETE ON history_imports
BEGIN SELECT RAISE(ABORT, 'immutable history association'); END;

INSERT INTO history_imports SELECT *,1 FROM import_copy;

DROP TABLE import_copy;

CREATE VIEW active_bindings AS
SELECT b.* FROM bindings b WHERE b.since_revision=(SELECT max(v.since_revision) FROM bindings v WHERE v.session_id=b.session_id);

CREATE VIEW session_access_versions AS
SELECT b.session_id,max(b.control_floor,coalesce((SELECT max(acl_revision) FROM session_shares a WHERE a.session_id=b.session_id),1)) AS revision
FROM active_bindings b;

CREATE TABLE handoff_attempts (
    attempt_id TEXT PRIMARY KEY NOT NULL CHECK(length(attempt_id)=32),
    command_id TEXT NOT NULL UNIQUE REFERENCES commands(command_id),
    session_id TEXT NOT NULL REFERENCES sessions(session_id),
    source_binding TEXT NOT NULL REFERENCES bindings(binding_id),
    target_binding TEXT NOT NULL UNIQUE CHECK(length(target_binding)=32),
    target_profile TEXT NOT NULL,
    target_revision INTEGER NOT NULL CHECK(target_revision>0),
    target_model TEXT NOT NULL,
    mode TEXT NOT NULL CHECK(mode IN ('Summary','Full','Empty')),
    through_seq INTEGER NOT NULL CHECK(through_seq>=0),
    manifest_hash BLOB NOT NULL CHECK(length(manifest_hash)=32),
    transfer_hash BLOB NOT NULL CHECK(length(transfer_hash)=32),
    transfer_bytes INTEGER NOT NULL CHECK(transfer_bytes BETWEEN 1 AND 65536),
    FOREIGN KEY(session_id,command_id) REFERENCES commands(session_id,command_id)
) STRICT;

CREATE INDEX attempts_by_session ON handoff_attempts(session_id);

CREATE TABLE handoff_outcomes (
    attempt_id TEXT PRIMARY KEY NOT NULL REFERENCES handoff_attempts(attempt_id),
    state TEXT NOT NULL CHECK(state IN ('completed','failed','unknown')),
    received_hash BLOB CHECK(length(received_hash)=32),
    received_bytes INTEGER CHECK(received_bytes BETWEEN 1 AND 65536),
    revision INTEGER NOT NULL CHECK(revision>0),
    recorded_at INTEGER NOT NULL,
    CHECK((received_hash IS NULL)=(received_bytes IS NULL)),
    CHECK(state<>'completed' OR received_hash IS NOT NULL),
    CHECK(state<>'failed' OR received_hash IS NULL)
) STRICT;

CREATE TABLE handoff_closures (
    attempt_id TEXT PRIMARY KEY NOT NULL REFERENCES handoff_attempts(attempt_id),
    command_id TEXT NOT NULL UNIQUE REFERENCES commands(command_id),
    decision TEXT NOT NULL CHECK(decision='closeWithoutRetry'),
    risk_confirmed INTEGER NOT NULL CHECK(risk_confirmed=1),
    previous_seq INTEGER NOT NULL CHECK(previous_seq>=0)
) STRICT;

CREATE VIEW unresolved_handoffs AS
SELECT a.* FROM handoff_attempts a LEFT JOIN handoff_outcomes o USING(attempt_id)
LEFT JOIN handoff_closures r USING(attempt_id)
WHERE r.command_id IS NULL AND (o.state IS NULL OR o.state='unknown');

DROP VIEW available_dispatch;

CREATE VIEW available_dispatch AS
SELECT c.* FROM dispatch_candidates c JOIN commands m USING(command_id,session_id)
JOIN active_bindings b ON b.session_id=c.session_id AND b.binding_id=m.binding_id
WHERE NOT EXISTS(SELECT 1 FROM handoff_holds h WHERE h.session_id=c.session_id)
AND NOT EXISTS(SELECT 1 FROM unresolved_handoffs u WHERE u.session_id=c.session_id);

CREATE TRIGGER binding_matches_session BEFORE INSERT ON bindings
WHEN NOT EXISTS (SELECT 1 FROM sessions s WHERE s.session_id=NEW.session_id AND
    ((NEW.since_revision=1 AND s.profile_id=NEW.profile_id AND s.profile_revision=NEW.profile_revision AND s.model=NEW.model)
    OR (NEW.since_revision>1 AND NEW.since_revision=s.revision AND NEW.namespace='mock-local'
        AND NEW.native_id=NEW.binding_id AND NOT EXISTS(SELECT 1 FROM bindings WHERE namespace=NEW.namespace AND native_id=NEW.native_id)
        AND EXISTS(SELECT 1 FROM handoff_attempts a JOIN handoff_outcomes o USING(attempt_id)
            JOIN active_bindings b ON a.source_binding=b.binding_id
            WHERE a.session_id=s.session_id AND a.target_binding=NEW.binding_id AND a.target_profile=NEW.profile_id
            AND a.target_revision=NEW.profile_revision AND a.target_model=NEW.model AND o.state='completed'
            AND o.revision=s.revision AND o.received_hash=a.transfer_hash AND o.received_bytes=a.transfer_bytes))))
BEGIN SELECT RAISE(ABORT, 'invalid binding'); END;

CREATE TRIGGER binding_no_replace BEFORE INSERT ON bindings
WHEN EXISTS (SELECT 1 FROM bindings WHERE rowid=NEW.rowid OR binding_id=NEW.binding_id OR (session_id=NEW.session_id AND since_revision=NEW.since_revision))
BEGIN SELECT RAISE(ABORT, 'immutable binding'); END;

CREATE TRIGGER binding_no_update BEFORE UPDATE ON bindings
BEGIN SELECT RAISE(ABORT, 'immutable binding'); END;

CREATE TRIGGER binding_no_delete BEFORE DELETE ON bindings
BEGIN SELECT RAISE(ABORT, 'immutable binding'); END;

CREATE TRIGGER handoff_attempts_no_update BEFORE UPDATE ON handoff_attempts
BEGIN SELECT RAISE(ABORT, 'immutable handoff evidence'); END;

CREATE TRIGGER handoff_attempts_no_delete BEFORE DELETE ON handoff_attempts
BEGIN SELECT RAISE(ABORT, 'immutable handoff evidence'); END;

CREATE TRIGGER handoff_attempts_no_replace BEFORE INSERT ON handoff_attempts
WHEN EXISTS(SELECT 1 FROM handoff_attempts WHERE rowid=NEW.rowid OR attempt_id=NEW.attempt_id OR command_id=NEW.command_id OR target_binding=NEW.target_binding)
BEGIN SELECT RAISE(ABORT, 'immutable handoff evidence'); END;

CREATE TRIGGER handoff_outcomes_no_update BEFORE UPDATE ON handoff_outcomes
BEGIN SELECT RAISE(ABORT, 'immutable handoff evidence'); END;

CREATE TRIGGER handoff_outcomes_no_delete BEFORE DELETE ON handoff_outcomes
BEGIN SELECT RAISE(ABORT, 'immutable handoff evidence'); END;

CREATE TRIGGER handoff_outcomes_no_replace BEFORE INSERT ON handoff_outcomes
WHEN EXISTS(SELECT 1 FROM handoff_outcomes WHERE rowid=NEW.rowid OR attempt_id=NEW.attempt_id)
BEGIN SELECT RAISE(ABORT, 'immutable handoff evidence'); END;

CREATE TRIGGER handoff_closures_no_update BEFORE UPDATE ON handoff_closures
BEGIN SELECT RAISE(ABORT, 'immutable handoff evidence'); END;

CREATE TRIGGER handoff_closures_no_delete BEFORE DELETE ON handoff_closures
BEGIN SELECT RAISE(ABORT, 'immutable handoff evidence'); END;

CREATE TRIGGER handoff_closures_no_replace BEFORE INSERT ON handoff_closures
WHEN EXISTS(SELECT 1 FROM handoff_closures WHERE rowid=NEW.rowid OR attempt_id=NEW.attempt_id OR command_id=NEW.command_id)
BEGIN SELECT RAISE(ABORT, 'immutable handoff evidence'); END;

DROP VIEW current_responders;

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
JOIN active_bindings ab ON ab.session_id=v.session_id AND v.acl_revision>ab.control_floor
JOIN session_shares a USING(session_id,acl_revision,target_id)
JOIN users u ON u.user_id=v.target_id AND u.role<>'Viewer'
JOIN sessions s USING(session_id) JOIN workspaces w USING(workspace_id) JOIN projects p USING(project_id)
WHERE (s.profile_id='mock' OR s.profile_id GLOB 'mock-*')
AND (v.target_id=p.owner_id OR EXISTS(SELECT 1 FROM project_members m WHERE m.project_id=p.project_id
    AND m.user_id=v.target_id AND m.scope IN ('execute','executeAndGitWrite')))
AND NOT EXISTS(SELECT 1 FROM membership_audit m WHERE m.project_id=p.project_id AND m.target_id=v.target_id
    AND m.acl_revision>a.project_revision AND m.scope IN ('view','gitWrite'));

DROP VIEW live_requests;

CREATE VIEW live_requests AS
SELECT r.*,t.turn_id,t.session_id,b.binding_id FROM interaction_requests r
JOIN turns t USING(command_id) JOIN outbox o USING(command_id)
JOIN commands c USING(command_id) JOIN active_bindings b ON b.binding_id=c.binding_id AND b.session_id=t.session_id
JOIN dispatch_attempts a USING(command_id,generation) JOIN dispatch_claims d USING(command_id,generation)
JOIN native_leases n ON n.binding_id=b.binding_id AND n.namespace=b.namespace AND n.native_id=b.native_id
    AND n.generation=r.generation AND n.holder=d.holder
WHERE o.state='attempting' AND t.state IN ('waiting_approval','waiting_input')
    AND b.namespace='mock-local' AND b.native_id=CASE b.since_revision WHEN 1 THEN t.session_id ELSE b.binding_id END AND r.state='pending';
