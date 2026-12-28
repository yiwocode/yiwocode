CREATE TABLE codex_profile_services (
    project_id TEXT NOT NULL,
    slot INTEGER NOT NULL CHECK(slot IN (1,2)),
    revision INTEGER NOT NULL,
    service_revision INTEGER NOT NULL CHECK(service_revision BETWEEN 1 AND 9007199254740991),
    PRIMARY KEY(project_id,slot,revision),
    FOREIGN KEY(project_id,slot,revision) REFERENCES native_profile_edits(project_id,slot,revision)
) STRICT;

INSERT INTO codex_profile_services(project_id,slot,revision,service_revision)
SELECT project_id,slot,revision,1 FROM native_profile_edits;

CREATE TRIGGER codex_profile_services_insert BEFORE INSERT ON codex_profile_services
WHEN EXISTS (SELECT 1 FROM codex_profile_services WHERE rowid=NEW.rowid OR
    (project_id=NEW.project_id AND slot=NEW.slot AND revision=NEW.revision))
BEGIN SELECT RAISE(ABORT,'immutable Codex profile service'); END;

CREATE TRIGGER codex_profile_services_update BEFORE UPDATE ON codex_profile_services
BEGIN SELECT RAISE(ABORT,'immutable Codex profile service'); END;

CREATE TRIGGER codex_profile_services_delete BEFORE DELETE ON codex_profile_services
BEGIN SELECT RAISE(ABORT,'immutable Codex profile service'); END;

CREATE TABLE codex_settings (
    command_id TEXT PRIMARY KEY NOT NULL REFERENCES coding_turns(command_id),
    binding_id TEXT NOT NULL REFERENCES bindings(binding_id),
    revision INTEGER NOT NULL CHECK(revision>0),
    model TEXT NOT NULL CHECK(length(model) BETWEEN 1 AND 128),
    effort TEXT NOT NULL CHECK(length(effort) BETWEEN 1 AND 32),
    UNIQUE(binding_id,revision)
) STRICT;

CREATE TRIGGER codex_settings_no_update BEFORE UPDATE ON codex_settings
BEGIN SELECT RAISE(ABORT,'immutable Codex settings'); END;

CREATE TRIGGER codex_settings_no_delete BEFORE DELETE ON codex_settings
BEGIN SELECT RAISE(ABORT,'immutable Codex settings'); END;

CREATE TRIGGER codex_settings_insert BEFORE INSERT ON codex_settings
WHEN EXISTS (SELECT 1 FROM codex_settings WHERE rowid=NEW.rowid OR command_id=NEW.command_id
    OR (binding_id=NEW.binding_id AND revision=NEW.revision))
  OR NOT EXISTS(SELECT 1 FROM commands c JOIN bindings b USING(binding_id)
      WHERE c.command_id=NEW.command_id AND c.binding_id=NEW.binding_id AND c.revision=NEW.revision
        AND b.namespace='codex-native' AND c.operation='turn.start'
        AND json_extract(CAST(c.canonical AS TEXT),'$.payload.content[0].name')='codex'
        AND json_extract(CAST(c.canonical AS TEXT),'$.payload.content[0].argument')='session-model '||NEW.model||' '||NEW.effort)
BEGIN SELECT RAISE(ABORT,'invalid Codex settings'); END;

CREATE TABLE codex_forks (
    session_id TEXT PRIMARY KEY NOT NULL REFERENCES sessions(session_id),
    command_id TEXT NOT NULL REFERENCES coding_turns(command_id),
    setting_command TEXT REFERENCES codex_settings(command_id),
    source_revision INTEGER NOT NULL CHECK(source_revision BETWEEN 1 AND 9007199254740991)
) STRICT;

CREATE TRIGGER codex_fork_no_replace BEFORE INSERT ON codex_forks
WHEN EXISTS(SELECT 1 FROM codex_forks WHERE rowid=NEW.rowid OR session_id=NEW.session_id)
BEGIN SELECT RAISE(ABORT, 'immutable Codex fork'); END;

CREATE TRIGGER codex_fork_no_update BEFORE UPDATE ON codex_forks
BEGIN SELECT RAISE(ABORT, 'immutable Codex fork'); END;

CREATE TRIGGER codex_fork_no_delete BEFORE DELETE ON codex_forks
BEGIN SELECT RAISE(ABORT, 'immutable Codex fork'); END;

CREATE VIEW coding_command_models AS
SELECT c.command_id,coalesce(
    CASE WHEN c.operation='turn.start' THEN
        json_extract(CAST(c.canonical AS TEXT),'$.payload.overrides.modelForTurn') END,
    CASE WHEN b.namespace='codex-native' THEN coalesce(
        (SELECT m.model FROM codex_settings m
         WHERE m.binding_id=c.binding_id AND m.revision<c.revision ORDER BY m.revision DESC LIMIT 1),
        b.model) END
) AS turn_model
FROM commands c JOIN bindings b USING(binding_id,session_id)
WHERE b.namespace IN ('rpi-native','pi-native','codex-native')
  AND c.operation IN ('turn.start','queue.add','queue.update');

CREATE VIEW native_queue_turns AS
SELECT t.session_id,c.binding_id,t.turn_id
FROM turns t JOIN commands c USING(command_id,session_id)
JOIN bindings b ON b.binding_id=c.binding_id
WHERE t.state IN ('accepted','running','waiting_input','waiting_approval')
  AND CASE WHEN b.namespace='codex-native' AND c.operation='turn.start' THEN
    NOT (json_extract(CAST(c.canonical AS TEXT),'$.payload.content[0].name') IS 'codex'
      AND json_extract(CAST(c.canonical AS TEXT),'$.payload.content[0].argument') GLOB 'session-model *')
    ELSE 1 END;

CREATE VIEW coding_services AS
SELECT x.session_id, m.command_id AS setting_command, m.model AS selected_model, m.effort AS selected_effort, CASE WHEN x.profile_id IN ('codex-1','codex-2') THEN r.service_revision ELSE x.profile_revision END AS service_revision
FROM active_coding x JOIN workspaces w ON w.workspace_id=x.workspace_id
JOIN active_bindings b ON b.session_id=x.session_id
LEFT JOIN codex_forks f ON f.session_id=x.session_id AND b.since_revision=1
LEFT JOIN codex_settings m ON m.command_id=coalesce(
    (SELECT h.command_id FROM codex_settings h WHERE h.binding_id=b.binding_id ORDER BY h.revision DESC LIMIT 1),
    f.setting_command)
LEFT JOIN codex_profile_services r ON r.project_id=w.project_id AND r.revision=x.profile_revision AND x.profile_id='codex-'||r.slot;

CREATE VIEW codex_fork_sources AS
SELECT s.owner_id,s.workspace_id,s.session_id,s.revision,b.binding_id,b.native_id,cs.setting_command,
       coalesce(cs.selected_model,b.model) AS model,b.profile_revision,coalesce(cs.selected_effort,x.effort) AS effort,c.command_id,h.native_turn,b.profile_id
FROM sessions s JOIN active_bindings b USING(session_id)
JOIN active_coding x USING(session_id,owner_id,workspace_id)
JOIN coding_services cs USING(session_id)
JOIN native_leases n ON n.native_id=b.native_id AND n.namespace=b.namespace
JOIN commands c ON c.binding_id=b.binding_id AND c.session_id=s.session_id
JOIN dispatch_attempts a ON a.command_id=c.command_id
JOIN coding_turns h ON h.command_id=c.command_id AND h.native_turn NOT LIKE 'rpc-%'
  AND json_extract(CAST(c.canonical AS TEXT),'$.payload.overrides.subagent') IS NOT 1
JOIN turns t ON t.command_id=c.command_id AND t.state='completed'
WHERE b.namespace='codex-native' AND x.profile_id=b.profile_id
  AND x.profile_revision=b.profile_revision AND x.model=b.model
  AND (b.profile_id='codex' OR b.profile_revision=(
    SELECT max(e.revision) FROM native_profile_edits e JOIN workspaces w USING(project_id)
    WHERE w.workspace_id=s.workspace_id AND b.profile_id='codex-'||e.slot))
  AND NOT EXISTS(SELECT 1 FROM turns r WHERE r.session_id=s.session_id AND r.state NOT IN ('completed','interrupted','failed','closed'))
  AND NOT EXISTS(SELECT 1 FROM archived_sessions r WHERE r.session_id=s.session_id)
  AND NOT EXISTS(SELECT 1 FROM history_imports r WHERE r.session_id=s.session_id)
  AND NOT EXISTS(SELECT 1 FROM handoff_holds r WHERE r.session_id=s.session_id)
  AND NOT EXISTS(SELECT 1 FROM unresolved_handoffs r WHERE r.session_id=s.session_id)
  AND NOT EXISTS(SELECT 1 FROM commands later JOIN coding_turns r USING(command_id)
    WHERE later.binding_id=c.binding_id AND later.session_id=s.session_id AND later.revision>c.revision
    AND r.native_turn NOT LIKE 'rpc-%'
    AND json_extract(CAST(later.canonical AS TEXT),'$.payload.overrides.subagent') IS NOT 1);
