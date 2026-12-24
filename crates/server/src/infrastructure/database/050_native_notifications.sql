DROP VIEW notification_access;

CREATE VIEW notification_access AS
SELECT v.session_id,v.target_id,v.acl_revision,'result' AS scope FROM current_session_views v
UNION ALL
SELECT session_id,target_id,acl_revision,'result' FROM current_responders WHERE acl_revision=1
UNION ALL
SELECT session_id,target_id,acl_revision,'service' FROM current_responders WHERE acl_revision=1
UNION ALL
SELECT s.session_id,s.owner_id,1,kind.scope FROM sessions s
JOIN active_coding b USING(session_id,owner_id,workspace_id)
JOIN workspaces w USING(workspace_id) JOIN projects p USING(project_id)
JOIN users u ON u.user_id=s.owner_id AND u.role<>'Viewer'
JOIN password_policy policy ON policy.user_id=u.user_id AND policy.disabled=0
CROSS JOIN (SELECT 'result' AS scope UNION ALL SELECT 'service') kind
WHERE b.profile_id IN ('rpi','agy','acp') AND p.removed=0
AND ((u.role='Admin' AND s.owner_id=p.owner_id)
    OR NOT EXISTS(SELECT 1 FROM history_imports h WHERE h.session_id=s.session_id))
AND (w.is_default=1 OR EXISTS (SELECT 1 FROM managed_worktrees t
    WHERE t.workspace_id=w.workspace_id AND t.project_id=p.project_id
    AND (p.owner_id=s.owner_id OR t.user_id=s.owner_id)))
AND (s.owner_id=p.owner_id OR EXISTS(SELECT 1 FROM project_members m WHERE m.project_id=p.project_id
    AND m.user_id=s.owner_id AND (m.scope='executeAndGitWrite' OR (w.is_default=1 AND m.scope='execute'))))
UNION ALL
SELECT session_id,target_id,acl_revision,'input' FROM current_responders r
WHERE NOT EXISTS(SELECT 1 FROM archived_sessions a WHERE a.session_id=r.session_id)
UNION ALL
SELECT session_id,target_id,acl_revision,'approval' FROM current_responders r
WHERE approve=1 AND NOT EXISTS(SELECT 1 FROM archived_sessions a WHERE a.session_id=r.session_id);
