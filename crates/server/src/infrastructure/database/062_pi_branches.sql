CREATE TABLE pi_branches (
    session_id TEXT PRIMARY KEY NOT NULL REFERENCES sessions(session_id),
    command_id TEXT NOT NULL REFERENCES pi_history(command_id),
    source_revision INTEGER NOT NULL CHECK(source_revision BETWEEN 1 AND 9007199254740991),
    position INTEGER CHECK(position BETWEEN 1 AND 4294967295),
    digest TEXT NOT NULL CHECK(length(digest)=64 AND digest NOT GLOB '*[^a-f0-9]*')
) STRICT;

CREATE TRIGGER pi_branch_no_replace BEFORE INSERT ON pi_branches
WHEN EXISTS(SELECT 1 FROM pi_branches WHERE rowid=NEW.rowid OR session_id=NEW.session_id)
BEGIN SELECT RAISE(ABORT, 'immutable Pi branch'); END;

CREATE TRIGGER pi_branch_no_update BEFORE UPDATE ON pi_branches
BEGIN SELECT RAISE(ABORT, 'immutable Pi branch'); END;

CREATE TRIGGER pi_branch_no_delete BEFORE DELETE ON pi_branches
BEGIN SELECT RAISE(ABORT, 'immutable Pi branch'); END;

CREATE VIEW pi_history_effects AS
WITH sealed AS NOT MATERIALIZED (
    SELECT c.command_id,c.binding_id,c.session_id,a.generation,t.state,h.digest,
           CASE WHEN json_extract(CAST(c.canonical AS TEXT),'$.payload.content[0].type')='native_command'
                THEN json_extract(CAST(c.canonical AS TEXT),'$.payload.content[0].name') END AS action
    FROM commands c JOIN dispatch_attempts a USING(command_id)
    JOIN pi_history h USING(command_id) JOIN turns t USING(command_id)
)
SELECT s.command_id,
    coalesce((SELECT p.state='completed' FROM sealed p
              WHERE p.binding_id=s.binding_id AND p.session_id=s.session_id
                AND p.generation<=s.generation AND p.action IS NOT 'rename'
              ORDER BY p.generation DESC LIMIT 1),0) AS copyable,
    coalesce((SELECT p.state='completed' AND p.action IS NOT 'compact' FROM sealed p
              WHERE p.binding_id=s.binding_id AND p.session_id=s.session_id
                AND p.generation<=s.generation AND p.action IS NOT 'rename'
                AND NOT (coalesce(p.action,'') IN ('compact','tree') AND p.state IN ('interrupted','failed')
                         AND EXISTS(SELECT 1 FROM sealed prev WHERE prev.binding_id=p.binding_id
                                    AND prev.session_id=p.session_id AND prev.generation=p.generation-1
                                    AND prev.digest=p.digest))
              ORDER BY p.generation DESC LIMIT 1),0) AS compactable
FROM sealed s;

CREATE VIEW pi_branch_sources AS
SELECT s.owner_id,s.workspace_id,s.session_id,s.revision,b.binding_id,b.native_id,b.model,
       b.profile_revision,x.effort,x.directory,c.command_id,h.digest
FROM sessions s JOIN active_bindings b USING(session_id)
JOIN active_coding x USING(session_id,owner_id,workspace_id)
JOIN native_leases n ON n.native_id=b.native_id AND n.namespace=b.namespace
JOIN commands c ON c.binding_id=b.binding_id AND c.session_id=s.session_id
JOIN dispatch_attempts a ON a.command_id=c.command_id AND a.generation=n.generation
JOIN pi_history h ON h.command_id=c.command_id
JOIN pi_history_effects e ON e.command_id=c.command_id AND e.copyable
JOIN turns t ON t.command_id=c.command_id AND t.state='completed'
WHERE b.namespace='pi-native' AND b.profile_id='pi' AND x.profile_id=b.profile_id
  AND x.profile_revision=b.profile_revision AND x.model=b.model
  AND NOT EXISTS(SELECT 1 FROM turns r WHERE r.session_id=s.session_id AND r.state NOT IN ('completed','interrupted','failed','closed'))
  AND NOT EXISTS(SELECT 1 FROM archived_sessions r WHERE r.session_id=s.session_id)
  AND NOT EXISTS(SELECT 1 FROM handoff_holds r WHERE r.session_id=s.session_id)
  AND NOT EXISTS(SELECT 1 FROM unresolved_handoffs r WHERE r.session_id=s.session_id);
