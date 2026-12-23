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
    OR (s.profile_id='rpi-history' AND owner.role='Admin' AND s.owner_id=p.owner_id))
AND (p.owner_id=a.user_id OR EXISTS (SELECT 1 FROM project_members m WHERE m.project_id=w.project_id AND m.user_id=a.user_id
     AND m.scope IN ('execute','executeAndGitWrite')))
AND (p.owner_id=a.target_id OR EXISTS (SELECT 1 FROM project_members m WHERE m.project_id=w.project_id AND m.user_id=a.target_id))
AND a.acl_revision=(SELECT max(x.acl_revision) FROM session_shares x
    WHERE x.session_id=a.session_id AND x.target_id=a.target_id)
AND NOT EXISTS (SELECT 1 FROM membership_audit m WHERE m.project_id=w.project_id
    AND m.acl_revision>a.project_revision AND ((m.action='project.revoke' AND m.target_id IN (a.user_id,a.target_id))
    OR (m.target_id=a.user_id AND m.scope IN ('view','gitWrite'))));
