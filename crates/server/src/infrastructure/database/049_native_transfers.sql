CREATE TABLE native_transfers (
    attempt_id TEXT PRIMARY KEY NOT NULL REFERENCES handoff_outcomes(attempt_id),
    native_id TEXT NOT NULL CHECK(length(native_id) BETWEEN 1 AND 128),
    directory TEXT NOT NULL UNIQUE CHECK(length(directory)=32 AND directory NOT GLOB '*[^0-9a-f]*'),
    effort TEXT NOT NULL CHECK(length(effort) BETWEEN 1 AND 32),
    answer_hash BLOB NOT NULL CHECK(length(answer_hash)=32)
) STRICT;

CREATE TRIGGER native_transfers_no_replace BEFORE INSERT ON native_transfers
WHEN EXISTS(SELECT 1 FROM native_transfers WHERE rowid=NEW.rowid OR attempt_id=NEW.attempt_id OR directory=NEW.directory)
    OR NOT EXISTS(SELECT 1 FROM handoff_outcomes o JOIN handoff_attempts a USING(attempt_id)
        JOIN active_bindings b ON b.binding_id=a.source_binding AND b.session_id=a.session_id
        WHERE o.attempt_id=NEW.attempt_id AND o.state='completed' AND a.target_revision=1
          AND ((b.namespace='rpi-native' AND a.target_profile='claude' AND NEW.effort='default')
            OR (b.namespace='claude-native' AND a.target_profile='rpi')))
BEGIN SELECT RAISE(ABORT, 'invalid native transfer'); END;

CREATE TRIGGER native_transfers_no_update BEFORE UPDATE ON native_transfers
BEGIN SELECT RAISE(ABORT, 'immutable native transfer'); END;

CREATE TRIGGER native_transfers_no_delete BEFORE DELETE ON native_transfers
BEGIN SELECT RAISE(ABORT, 'immutable native transfer'); END;

DROP TRIGGER binding_matches_session;

CREATE TRIGGER binding_matches_session BEFORE INSERT ON bindings
WHEN NOT EXISTS (SELECT 1 FROM sessions s WHERE s.session_id=NEW.session_id AND
    ((NEW.since_revision=1 AND s.profile_id=NEW.profile_id AND s.profile_revision=NEW.profile_revision AND s.model=NEW.model)
    OR (NEW.since_revision>1 AND NEW.since_revision=s.revision
        AND NOT EXISTS(SELECT 1 FROM bindings WHERE namespace=NEW.namespace AND native_id=NEW.native_id)
        AND EXISTS(SELECT 1 FROM handoff_attempts a JOIN handoff_outcomes o USING(attempt_id)
            JOIN active_bindings b ON a.source_binding=b.binding_id AND b.session_id=a.session_id
            LEFT JOIN native_transfers n USING(attempt_id)
            WHERE a.session_id=s.session_id AND a.target_binding=NEW.binding_id AND a.target_profile=NEW.profile_id
            AND a.target_revision=NEW.profile_revision AND a.target_model=NEW.model AND o.state='completed'
            AND o.revision=s.revision AND o.received_hash=a.transfer_hash AND o.received_bytes=a.transfer_bytes
            AND ((b.namespace='mock-local' AND NEW.namespace='mock-local' AND NEW.native_id=NEW.binding_id)
                OR (NEW.namespace=a.target_profile||'-native' AND NEW.native_id=n.native_id))))))
BEGIN SELECT RAISE(ABORT, 'invalid binding'); END;

CREATE VIEW active_coding AS
SELECT b.session_id,o.owner_id,o.workspace_id,b.profile_id,b.profile_revision,b.model,
    CASE WHEN b.since_revision=1 THEN o.effort ELSE n.effort END AS effort,
    coalesce(n.directory,b.session_id) AS directory
FROM active_bindings b JOIN coding_opens o USING(session_id)
LEFT JOIN handoff_attempts a ON a.target_binding=b.binding_id AND a.session_id=b.session_id
LEFT JOIN native_transfers n ON n.attempt_id=a.attempt_id AND n.native_id=b.native_id
WHERE (b.since_revision=1 AND b.profile_id=o.profile_id AND b.profile_revision=o.profile_revision AND b.model=o.model)
   OR (b.since_revision>1 AND n.attempt_id IS NOT NULL);

DROP VIEW current_responders;

CREATE VIEW current_responders AS
SELECT s.session_id,s.owner_id AS target_id,1 AS acl_revision,1 AS approve
FROM sessions s JOIN active_bindings b USING(session_id) JOIN workspaces w USING(workspace_id) JOIN projects p USING(project_id)
JOIN users u ON u.user_id=s.owner_id AND u.role<>'Viewer'
JOIN password_policy policy ON policy.user_id=u.user_id AND policy.disabled=0
WHERE (b.profile_id IN ('mock','codex','codex-1','codex-2','claude') OR b.profile_id GLOB 'mock-*') AND p.removed=0
AND ((u.role='Admin' AND s.owner_id=p.owner_id)
    OR NOT EXISTS(SELECT 1 FROM history_imports h WHERE h.session_id=s.session_id))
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
WHERE (ab.profile_id='mock' OR ab.profile_id GLOB 'mock-*')
AND (v.target_id=p.owner_id OR EXISTS(SELECT 1 FROM project_members m WHERE m.project_id=p.project_id
    AND m.user_id=v.target_id AND m.scope IN ('execute','executeAndGitWrite')))
AND NOT EXISTS(SELECT 1 FROM membership_audit m WHERE m.project_id=p.project_id AND m.target_id=v.target_id
    AND m.acl_revision>a.project_revision AND m.scope IN ('view','gitWrite'));
