ALTER TABLE coding_opens RENAME TO prior_opens;

CREATE TABLE coding_opens (
    session_id TEXT PRIMARY KEY NOT NULL CHECK(length(session_id)=32),
    owner_id TEXT NOT NULL REFERENCES users(user_id),
    device_id BLOB NOT NULL CHECK(length(device_id)=16),
    create_key BLOB NOT NULL CHECK(length(create_key)=32),
    workspace_id TEXT NOT NULL REFERENCES workspaces(workspace_id),
    profile_id TEXT NOT NULL CHECK(profile_id IN ('codex','codex-1','codex-2','rpi','claude','agy','acp','pi','grok')),
    profile_revision INTEGER NOT NULL CHECK(profile_revision>=1),
    model TEXT NOT NULL CHECK(length(model) BETWEEN 1 AND 128),
    effort TEXT NOT NULL CHECK(length(effort) BETWEEN 1 AND 32),
    acl_revision INTEGER NOT NULL CHECK(acl_revision>=1),
    attempted_at INTEGER NOT NULL,
    UNIQUE(owner_id,create_key)
) STRICT;

INSERT INTO coding_opens SELECT * FROM prior_opens;

DROP VIEW active_coding;

DROP TRIGGER history_import_no_replace;

DROP TABLE prior_opens;

CREATE TRIGGER coding_opens_no_replace BEFORE INSERT ON coding_opens
WHEN EXISTS(SELECT 1 FROM coding_opens WHERE rowid=NEW.rowid OR session_id=NEW.session_id OR (owner_id=NEW.owner_id AND create_key=NEW.create_key))
BEGIN SELECT RAISE(ABORT, 'immutable coding record'); END;

CREATE TRIGGER coding_opens_no_update BEFORE UPDATE ON coding_opens
BEGIN SELECT RAISE(ABORT, 'immutable coding record'); END;

CREATE TRIGGER coding_opens_no_delete BEFORE DELETE ON coding_opens
BEGIN SELECT RAISE(ABORT, 'immutable coding record'); END;

CREATE UNIQUE INDEX grok_threads ON bindings(native_id) WHERE namespace='grok-native';

DROP TRIGGER session_initial_binding;

CREATE TRIGGER session_initial_binding AFTER INSERT ON sessions
WHEN NEW.profile_id NOT IN ('rpi-history','codex','codex-1','codex-2','rpi','claude','agy','acp','pi','grok')
BEGIN
    INSERT INTO bindings(binding_id,session_id,profile_id,profile_revision,model,namespace,native_id)
    VALUES(lower(hex(randomblob(16))),NEW.session_id,NEW.profile_id,NEW.profile_revision,NEW.model,
        CASE NEW.profile_id WHEN 'mock' THEN 'mock-local' WHEN 'rpi-probe' THEN 'rpi-isolated' WHEN 'rpi-test' THEN 'rpi-offline'
        ELSE (SELECT 'mock-local' FROM current_profiles p JOIN workspaces w USING(project_id)
              WHERE w.workspace_id=NEW.workspace_id AND p.profile_id=NEW.profile_id
              AND p.revision=NEW.profile_revision AND p.model=NEW.model AND p.executable='mock') END,NEW.session_id);
END;

CREATE TRIGGER history_import_no_replace BEFORE INSERT ON history_imports
WHEN EXISTS (SELECT 1 FROM history_imports WHERE rowid=NEW.rowid OR session_id=NEW.session_id
    OR event_id=NEW.event_id OR request_id=NEW.request_id
    OR (project_id=NEW.project_id AND selector=NEW.selector))
    OR NOT EXISTS (SELECT 1 FROM sessions s JOIN workspaces w USING(workspace_id)
        WHERE s.session_id=NEW.session_id AND s.owner_id=NEW.user_id AND w.project_id=NEW.project_id
        AND (s.profile_id='rpi-history' OR (s.profile_id='rpi' AND EXISTS (
            SELECT 1 FROM bindings b JOIN coding_opens o USING(session_id)
            WHERE b.session_id=s.session_id AND b.since_revision=1 AND b.namespace='rpi-native'
            AND b.profile_id='rpi' AND b.model=s.model AND o.model=s.model AND o.profile_id='rpi'
            AND o.owner_id=NEW.user_id AND o.workspace_id=s.workspace_id AND o.device_id=NEW.device_id))))
BEGIN SELECT RAISE(ABORT, 'invalid history association'); END;

CREATE VIEW active_coding AS
SELECT b.session_id,o.owner_id,o.workspace_id,b.profile_id,b.profile_revision,b.model,
    CASE WHEN b.since_revision=1 THEN o.effort ELSE n.effort END AS effort,
    coalesce(n.directory,b.session_id) AS directory
FROM active_bindings b JOIN coding_opens o USING(session_id)
LEFT JOIN handoff_attempts a ON a.target_binding=b.binding_id AND a.session_id=b.session_id
LEFT JOIN native_transfers n ON n.attempt_id=a.attempt_id AND n.native_id=b.native_id
WHERE (b.since_revision=1 AND b.profile_id=o.profile_id AND b.profile_revision=o.profile_revision AND b.model=o.model)
   OR (b.since_revision>1 AND n.attempt_id IS NOT NULL);

CREATE TABLE grok_history (
    command_id TEXT PRIMARY KEY NOT NULL REFERENCES coding_turns(command_id),
    request_id TEXT NOT NULL UNIQUE CHECK(length(request_id)=36),
    digest TEXT NOT NULL CHECK(length(digest)=64 AND digest NOT GLOB '*[^a-f0-9]*')
) STRICT;

CREATE TRIGGER grok_history_no_replace BEFORE INSERT ON grok_history
WHEN EXISTS(SELECT 1 FROM grok_history WHERE request_id=NEW.request_id OR rowid=NEW.rowid OR command_id=NEW.command_id)
BEGIN SELECT RAISE(ABORT, 'immutable Grok history'); END;

CREATE TRIGGER grok_history_no_update BEFORE UPDATE ON grok_history
BEGIN SELECT RAISE(ABORT, 'immutable Grok history'); END;

CREATE TRIGGER grok_history_no_delete BEFORE DELETE ON grok_history
BEGIN SELECT RAISE(ABORT, 'immutable Grok history'); END;
