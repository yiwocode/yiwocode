-- Every version is considered, including effects first recorded after backup.
-- User withdrawals are separate commands on the same logical entry.
-- A worker cancellation refers to the original command directly. A
-- recovery requeue also emits queue.updated but has no new command.
WITH withdrawals AS (
    SELECT e.session_id,x.turn_id,max(e.revision) AS revision
    FROM fence.queue_events e JOIN fence.commands x USING(session_id,command_id)
    WHERE (e.kind='queue.cancelled' AND x.operation IN ('queue.add','queue.update','queue.cancel'))
        OR (e.kind='queue.updated' AND x.operation='queue.update' AND x.revision=e.revision)
    GROUP BY e.session_id,x.turn_id
), evaluated AS (
SELECT c.command_id,c.session_id,
    CASE
        WHEN a.attempt_id IS NULL AND (
            prior.state IN ('attempting','dispatched','unknown','completed','failed','closed')
            OR EXISTS(SELECT 1 FROM fence.dispatch_audit d WHERE d.command_id=c.command_id
                AND d.state NOT IN ('queued','claimed','blocked','cancelled'))) THEN 'quarantined'
        WHEN a.generation<>(SELECT max(generation) FROM fence.dispatch_claims WHERE command_id=c.command_id)
            THEN 'quarantined'
        WHEN c.operation IN ('queue.add','queue.update')
            AND coalesce(w.revision,0)>c.revision THEN CASE
                WHEN o.state='cancelled' AND a.attempt_id IS NULL THEN 'history'
                ELSE 'quarantined' END
        -- Explicit resolution preserves the original unknown outbox. Its
        -- event belongs to the resolution command, not the affected command.
        WHEN resolution.command_id IS NOT NULL THEN CASE
            WHEN o.state='unknown' AND audit.state='closed' AND event.kind='dispatch.resolved'
                AND event.command_id=resolution.command_id AND resolution.previous_seq+1=audit.seq
                AND (c.operation IN ('turn.steer','turn.follow_up') OR turn.state='closed')
            THEN 'history' ELSE 'quarantined' END
        WHEN o.state='cancelled' AND a.attempt_id IS NULL THEN CASE
            WHEN c.operation='turn.start' AND turn.state='interrupted' AND EXISTS(
                SELECT 1 FROM fence.events e WHERE e.session_id=c.session_id
                AND e.turn_id=c.turn_id AND e.kind='turn.interrupted') THEN 'history'
            WHEN c.operation IN ('turn.steer','turn.follow_up') AND audit.state='cancelled'
                AND event.command_id=c.command_id AND event.kind='session.updated' THEN 'history'
            ELSE 'quarantined' END
        WHEN a.attempt_id IS NOT NULL AND (audit.state IS NOT o.state
            OR event.command_id IS NOT c.command_id) THEN 'quarantined'
        WHEN o.state IN ('completed','failed','cancelled') AND a.attempt_id IS NOT NULL THEN CASE
            WHEN c.operation IN ('turn.steer','turn.follow_up') AND event.kind='session.updated'
                THEN 'history'
            WHEN turn.state=CASE o.state WHEN 'cancelled' THEN 'interrupted' ELSE o.state END
                AND event.kind='turn.'||turn.state THEN 'history'
            ELSE 'quarantined' END
        WHEN o.state IN ('attempting','dispatched','unknown') AND a.attempt_id IS NOT NULL
            THEN 'unknown'
        WHEN a.attempt_id IS NOT NULL OR o.state NOT IN ('queued','claimed','blocked')
            OR prior.command_id IS NULL OR prior.state NOT IN ('queued','claimed','blocked')
            OR q.command_id IS NULL OR original.command_id IS NULL
            OR c.operation NOT IN ('queue.add','queue.update') THEN 'quarantined'
        WHEN o.state='claimed' AND NOT EXISTS(
            SELECT 1 FROM fence.dispatch_claims WHERE command_id=c.command_id) THEN 'quarantined'
        WHEN f.login_id IS NULL OR p.user_id IS NULL OR g.command_id IS NULL
            OR f.created_at>c.recorded_at OR c.server_id<>(SELECT server_id FROM fence.server_meta)
            THEN 'quarantined'
        WHEN f.revoked_at IS NOT NULL OR u.credential_version<>f.credential_version
            OR p.disabled=1 OR u.role='Viewer'
            -- The queue belongs to the executing owner. RPi has no prompt responder.
            OR NOT EXISTS(SELECT 1 FROM fence.sessions s
                JOIN fence.workspaces w USING(workspace_id)
                JOIN fence.projects project USING(project_id)
                WHERE s.session_id=c.session_id AND s.owner_id=c.user_id AND project.removed=0
                AND (w.is_default=1 OR EXISTS(SELECT 1 FROM fence.managed_worktrees t
                    WHERE t.workspace_id=w.workspace_id AND t.project_id=w.project_id
                    AND (project.owner_id=c.user_id OR t.user_id=c.user_id)))
                AND (project.owner_id=c.user_id OR EXISTS(SELECT 1 FROM fence.project_members m
                    WHERE m.project_id=w.project_id AND m.user_id=c.user_id
                    AND (m.scope='executeAndGitWrite' OR (w.is_default=1 AND m.scope='execute')))))
            OR EXISTS(SELECT 1 FROM fence.membership_audit m JOIN fence.workspaces w USING(project_id)
                JOIN fence.sessions s USING(workspace_id) WHERE s.session_id=c.session_id
                AND m.target_id=c.user_id AND m.acl_revision>g.acl_revision
                AND (m.action='project.revoke' OR m.scope IN ('view','gitWrite')
                    OR (w.is_default=0 AND m.scope='execute'))) THEN 'revoked'
        WHEN b.binding_id IS NULL OR f.expires_at<=(SELECT recorded_at FROM fence.backup_manifest) THEN 'quarantined'
        ELSE 'blocked'
    END AS decision,
    a.attempt_id, o.state, resolution.command_id AS closure,
    EXISTS(SELECT 1 FROM fence.device_families n WHERE n.user_id=c.user_id AND n.revoked_at IS NULL
        AND n.server_id=c.server_id AND n.login_id<>c.login_id AND n.credential_version=u.credential_version
        AND n.expires_at>(SELECT recorded_at FROM fence.backup_manifest)
        AND NOT EXISTS(SELECT 1 FROM main.device_families d WHERE d.login_id=n.login_id)) AS newer_login
FROM fence.commands c JOIN fence.outbox o USING(command_id)
LEFT JOIN main.outbox prior USING(command_id)
LEFT JOIN fence.dispatch_attempts a USING(command_id)
LEFT JOIN fence.dispatch_resolutions resolution ON resolution.attempt_id=a.attempt_id
LEFT JOIN fence.dispatch_audit audit ON audit.command_id=c.command_id
    AND audit.seq=(SELECT max(seq) FROM fence.dispatch_audit WHERE command_id=c.command_id)
LEFT JOIN fence.events event ON event.session_id=c.session_id AND event.seq=audit.seq AND event.turn_id=c.turn_id
LEFT JOIN fence.turns turn ON turn.command_id=c.command_id AND turn.session_id=c.session_id AND turn.turn_id=c.turn_id
LEFT JOIN fence.dispatch_grants g ON g.command_id=c.command_id
LEFT JOIN withdrawals w ON w.session_id=c.session_id AND w.turn_id=c.turn_id
LEFT JOIN fence.queue_entries q ON q.command_id=c.command_id AND q.entry_id=c.turn_id
LEFT JOIN main.queue_entries original ON original.command_id=c.command_id AND original.entry_id=c.turn_id
LEFT JOIN fence.device_families f ON f.login_id=c.login_id AND f.device_id=c.device_id
    AND f.user_id=c.user_id AND f.server_id=c.server_id AND f.client=c.client
LEFT JOIN fence.users u ON u.user_id=c.user_id
LEFT JOIN fence.password_policy p ON p.user_id=c.user_id
LEFT JOIN fence.active_bindings b ON b.session_id=c.session_id AND b.binding_id=c.binding_id
)
INSERT INTO restore_decisions
SELECT command_id,session_id,decision,
    CASE WHEN decision IN ('history','unknown') THEN attempt_id END,
    CASE WHEN decision='history' AND closure IS NOT NULL THEN 'closed' ELSE state END,
    newer_login,?,unixepoch()
FROM evaluated
