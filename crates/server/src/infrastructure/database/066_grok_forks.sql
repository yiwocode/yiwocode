CREATE TABLE grok_compactable (
    command_id TEXT PRIMARY KEY NOT NULL REFERENCES grok_history(command_id)
) STRICT;

CREATE TRIGGER grok_compactable_no_replace BEFORE INSERT ON grok_compactable
WHEN EXISTS(SELECT 1 FROM grok_compactable WHERE rowid=NEW.rowid OR command_id=NEW.command_id)
BEGIN SELECT RAISE(ABORT, 'immutable Grok command report'); END;

CREATE TRIGGER grok_compactable_no_update BEFORE UPDATE ON grok_compactable
BEGIN SELECT RAISE(ABORT, 'immutable Grok command report'); END;

CREATE TRIGGER grok_compactable_no_delete BEFORE DELETE ON grok_compactable
BEGIN SELECT RAISE(ABORT, 'immutable Grok command report'); END;

CREATE TABLE grok_forks (
    session_id TEXT PRIMARY KEY NOT NULL REFERENCES sessions(session_id),
    command_id TEXT NOT NULL REFERENCES grok_history(command_id),
    source_revision INTEGER NOT NULL CHECK(source_revision BETWEEN 1 AND 9007199254740991)
) STRICT;

CREATE TRIGGER grok_fork_no_replace BEFORE INSERT ON grok_forks
WHEN EXISTS(SELECT 1 FROM grok_forks WHERE rowid=NEW.rowid OR session_id=NEW.session_id)
BEGIN SELECT RAISE(ABORT, 'immutable Grok fork'); END;

CREATE TRIGGER grok_fork_no_update BEFORE UPDATE ON grok_forks
BEGIN SELECT RAISE(ABORT, 'immutable Grok fork'); END;

CREATE TRIGGER grok_fork_no_delete BEFORE DELETE ON grok_forks
BEGIN SELECT RAISE(ABORT, 'immutable Grok fork'); END;

CREATE VIEW grok_fork_sources AS
SELECT s.owner_id,s.workspace_id,s.session_id,s.revision,b.binding_id,b.native_id,b.model,
       b.profile_revision,x.effort,c.command_id,h.digest
FROM sessions s JOIN active_bindings b USING(session_id)
JOIN active_coding x USING(session_id,owner_id,workspace_id)
JOIN native_leases n ON n.native_id=b.native_id AND n.namespace=b.namespace
JOIN commands c ON c.binding_id=b.binding_id AND c.session_id=s.session_id
JOIN dispatch_attempts a ON a.command_id=c.command_id AND a.generation=n.generation
JOIN grok_history h ON h.command_id=c.command_id
JOIN turns t ON t.command_id=c.command_id AND t.state='completed'
WHERE b.namespace='grok-native' AND b.profile_id='grok' AND x.profile_id=b.profile_id
  AND x.profile_revision=b.profile_revision AND x.model=b.model
  AND NOT EXISTS(SELECT 1 FROM turns r WHERE r.session_id=s.session_id AND r.state NOT IN ('completed','interrupted','failed','closed'))
  AND NOT EXISTS(SELECT 1 FROM archived_sessions r WHERE r.session_id=s.session_id)
  AND NOT EXISTS(SELECT 1 FROM history_imports r WHERE r.session_id=s.session_id)
  AND NOT EXISTS(SELECT 1 FROM handoff_holds r WHERE r.session_id=s.session_id)
  AND NOT EXISTS(SELECT 1 FROM unresolved_handoffs r WHERE r.session_id=s.session_id);
