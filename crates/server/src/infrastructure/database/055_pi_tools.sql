DROP VIEW live_requests;

CREATE VIEW live_requests AS
SELECT r.*,t.turn_id,t.session_id,b.binding_id FROM interaction_requests r
JOIN turns t USING(command_id) JOIN outbox o USING(command_id)
JOIN commands c USING(command_id) JOIN active_bindings b ON b.binding_id=c.binding_id AND b.session_id=t.session_id
JOIN dispatch_attempts a USING(command_id,generation) JOIN dispatch_claims d USING(command_id,generation)
JOIN native_leases n ON n.binding_id=b.binding_id AND n.namespace=b.namespace AND n.native_id=b.native_id
    AND n.generation=r.generation AND n.holder=d.holder
WHERE o.state='attempting' AND t.state IN ('waiting_approval','waiting_input')
    AND ((b.namespace='mock-local' AND b.native_id=CASE b.since_revision WHEN 1 THEN t.session_id ELSE b.binding_id END)
    OR (b.namespace IN ('codex-native','claude-native','pi-native','rpi-native') AND r.kind='approval' AND EXISTS(SELECT 1 FROM coding_approvals a WHERE a.request_id=r.request_id))
    OR (b.namespace='codex-native' AND r.kind='input' AND t.state='waiting_input'
        AND EXISTS(SELECT 1 FROM coding_inputs i WHERE i.request_id=r.request_id))) AND r.state='pending';

DROP VIEW current_responders;

CREATE VIEW current_responders AS
SELECT s.session_id,s.owner_id AS target_id,1 AS acl_revision,1 AS approve
FROM sessions s JOIN active_bindings b USING(session_id) JOIN workspaces w USING(workspace_id) JOIN projects p USING(project_id)
JOIN users u ON u.user_id=s.owner_id AND u.role<>'Viewer'
JOIN password_policy policy ON policy.user_id=u.user_id AND policy.disabled=0
WHERE (b.profile_id IN ('mock','codex','codex-1','codex-2','claude','pi','rpi') OR b.profile_id GLOB 'mock-*') AND p.removed=0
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
WHERE b.profile_id IN ('agy','acp') AND p.removed=0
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
