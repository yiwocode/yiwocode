DROP TRIGGER history_import_no_replace;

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

DROP VIEW current_session_views;

CREATE VIEW current_session_views AS
SELECT a.session_id,a.target_id,a.acl_revision
FROM session_shares a
JOIN sessions s ON s.session_id=a.session_id AND s.owner_id=a.user_id
JOIN workspaces w ON w.workspace_id=s.workspace_id
JOIN projects p ON p.project_id=w.project_id AND p.removed=0
JOIN users owner ON owner.user_id=a.user_id AND owner.credential_version=a.owner_version AND owner.role<>'Viewer'
JOIN users target ON target.user_id=a.target_id AND target.credential_version=a.target_version
JOIN password_policy op ON op.user_id=a.user_id AND op.disabled=0
JOIN password_policy tp ON tp.user_id=a.target_id AND tp.disabled=0
WHERE a.action='share.view'
AND (s.profile_id IN ('mock','codex','codex-1','codex-2') OR s.profile_id GLOB 'mock-*'
    OR ((s.profile_id='rpi-history' OR (s.profile_id='rpi' AND EXISTS (SELECT 1 FROM history_imports h WHERE h.session_id=s.session_id))) AND owner.role='Admin' AND s.owner_id=p.owner_id))
AND (w.is_default=1 OR EXISTS (SELECT 1 FROM managed_worktrees t
    WHERE t.workspace_id=w.workspace_id AND t.project_id=p.project_id
    AND (p.owner_id=a.user_id OR t.user_id=a.user_id)))
AND (p.owner_id=a.user_id OR EXISTS (SELECT 1 FROM project_members m WHERE m.project_id=w.project_id AND m.user_id=a.user_id
     AND (m.scope='executeAndGitWrite' OR (w.is_default=1 AND m.scope='execute'))))
AND (p.owner_id=a.target_id OR EXISTS (SELECT 1 FROM project_members m WHERE m.project_id=w.project_id AND m.user_id=a.target_id))
AND a.acl_revision=(SELECT max(x.acl_revision) FROM session_shares x
    WHERE x.session_id=a.session_id AND x.target_id=a.target_id)
AND NOT EXISTS (SELECT 1 FROM membership_audit m WHERE m.project_id=w.project_id
    AND m.acl_revision>a.project_revision AND ((m.action='project.revoke' AND m.target_id IN (a.user_id,a.target_id))
    OR (m.target_id=a.user_id AND (m.scope IN ('view','gitWrite') OR (w.is_default=0 AND m.scope='execute')))));
