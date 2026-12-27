CREATE TABLE claude_checkpoints (
    command_id TEXT PRIMARY KEY NOT NULL REFERENCES turns(command_id),
    verified_read TEXT CHECK(verified_read IS NULL OR (json_valid(verified_read) AND length(verified_read) BETWEEN 1 AND 8192)),
    file_restore TEXT CHECK(file_restore IS NULL OR (json_valid(file_restore) AND length(file_restore) BETWEEN 1 AND 65536)),
    message_uuid TEXT NOT NULL CHECK(length(message_uuid)=36 AND message_uuid NOT GLOB '*[^0-9a-f-]*')
) STRICT;

CREATE TRIGGER claude_checkpoint_no_replace BEFORE INSERT ON claude_checkpoints
WHEN EXISTS(SELECT 1 FROM claude_checkpoints WHERE rowid=NEW.rowid OR command_id=NEW.command_id)
BEGIN SELECT RAISE(ABORT, 'immutable Claude checkpoint'); END;

CREATE TRIGGER claude_checkpoint_no_update BEFORE UPDATE ON claude_checkpoints
BEGIN SELECT RAISE(ABORT, 'immutable Claude checkpoint'); END;

CREATE TRIGGER claude_checkpoint_no_delete BEFORE DELETE ON claude_checkpoints
BEGIN SELECT RAISE(ABORT, 'immutable Claude checkpoint'); END;

CREATE TABLE claude_forks (
    cleared INTEGER NOT NULL DEFAULT 0 CHECK(cleared IN (0,1)),
    session_id TEXT PRIMARY KEY NOT NULL REFERENCES sessions(session_id),
    command_id TEXT NOT NULL REFERENCES claude_checkpoints(command_id),
    source_revision INTEGER NOT NULL CHECK(source_revision BETWEEN 1 AND 9007199254740991)
) STRICT;

CREATE TRIGGER claude_fork_no_replace BEFORE INSERT ON claude_forks
WHEN EXISTS(SELECT 1 FROM claude_forks WHERE rowid=NEW.rowid OR session_id=NEW.session_id)
BEGIN SELECT RAISE(ABORT, 'immutable Claude fork'); END;

CREATE TRIGGER claude_fork_no_update BEFORE UPDATE ON claude_forks
BEGIN SELECT RAISE(ABORT, 'immutable Claude fork'); END;

CREATE TRIGGER claude_fork_no_delete BEFORE DELETE ON claude_forks
BEGIN SELECT RAISE(ABORT, 'immutable Claude fork'); END;

CREATE VIEW claude_fork_sources AS
SELECT s.owner_id,s.workspace_id,s.session_id,s.revision,b.binding_id,b.native_id,b.model,
       b.profile_revision,x.effort,c.command_id,h.message_uuid
FROM sessions s JOIN active_bindings b USING(session_id)
JOIN active_coding x USING(session_id,owner_id,workspace_id)
JOIN native_leases n ON n.native_id=b.native_id AND n.namespace=b.namespace
JOIN commands c ON c.binding_id=b.binding_id AND c.session_id=s.session_id
JOIN dispatch_attempts a ON a.command_id=c.command_id AND a.generation=n.generation
JOIN claude_checkpoints h ON h.command_id=c.command_id
JOIN turns t ON t.command_id=c.command_id AND t.state='completed'
WHERE b.namespace='claude-native' AND b.profile_id='claude' AND x.profile_id=b.profile_id
  AND x.profile_revision=b.profile_revision AND x.model=b.model
  AND NOT EXISTS(SELECT 1 FROM turns r WHERE r.session_id=s.session_id AND r.state NOT IN ('completed','interrupted','failed','closed'))
  AND NOT EXISTS(SELECT 1 FROM archived_sessions r WHERE r.session_id=s.session_id)
  AND NOT EXISTS(SELECT 1 FROM history_imports r WHERE r.session_id=s.session_id)
  AND NOT EXISTS(SELECT 1 FROM handoff_holds r WHERE r.session_id=s.session_id)
  AND NOT EXISTS(SELECT 1 FROM unresolved_handoffs r WHERE r.session_id=s.session_id);
