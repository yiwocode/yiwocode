DROP TRIGGER history_import_no_replace;

CREATE TRIGGER history_import_no_replace BEFORE INSERT ON history_imports
WHEN EXISTS (SELECT 1 FROM history_imports WHERE rowid=NEW.rowid OR session_id=NEW.session_id
    OR event_id=NEW.event_id OR request_id=NEW.request_id
    OR (project_id=NEW.project_id AND selector=NEW.selector))
    OR NOT EXISTS (SELECT 1 FROM sessions s JOIN workspaces w USING(workspace_id)
        WHERE s.session_id=NEW.session_id AND s.owner_id=NEW.user_id AND w.project_id=NEW.project_id
        AND (s.profile_id='rpi-history' OR (s.profile_id IN ('rpi','claude') AND EXISTS (
            SELECT 1 FROM bindings b JOIN coding_opens o USING(session_id)
            WHERE b.session_id=s.session_id AND b.since_revision=1 AND b.namespace=CASE s.profile_id WHEN 'rpi' THEN 'rpi-native' ELSE 'claude-native' END
            AND b.profile_id=s.profile_id AND b.model=s.model AND o.model=s.model AND o.profile_id=s.profile_id
            AND o.owner_id=NEW.user_id AND o.workspace_id=s.workspace_id AND o.device_id=NEW.device_id))))
BEGIN SELECT RAISE(ABORT, 'invalid history association'); END;
